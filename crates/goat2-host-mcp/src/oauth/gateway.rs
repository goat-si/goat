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

mod draft_send;
mod errors;
mod grants;
mod peer;
mod policy;
mod stream;
mod upstream;

use std::sync::Arc;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use goat2_acp_mcp_bridge::session_recovery;
use goat2_acp_mcp_bridge::tool_catalog::{self, DescribeCall};

use super::McpOAuthBroker;
use super::credential::UpstreamCredential;
use super::gateway_transfer::WorkspaceCall;
use super::host_call::HostCall;
use super::message_filter::{MessageFilter, requests_in};
use super::refresh::TokenFailure;
use super::refusal_text::server_label;
use super::replay_gate::{ApprovalRules, ReplayGate};
use super::server_requests::{self, PromptReach, SignInNeed};
use super::session_loss::SecondChance;
use super::tool_lists::ListOf;

pub use errors::GATEWAY_SIGN_IN_ERROR;
pub(super) use errors::{access_not_recorded, refusal};
pub(crate) use grants::GatewayGrants;
pub use grants::{GATEWAY_TOKEN_PREFIX, GatewayGrant};
pub(super) use stream::{
    MAX_GATEWAY_RESPONSE_BYTES, answer_head, drain_utf8_for_redaction, read_answer, with_head,
};
pub(super) use upstream::{SSE_CONNECT_DEADLINE, Upstream};

use errors::{AsksSignIn, refresh_unavailable, sign_in_required};
use policy::{PolicyContext, PolicyOutcome, evaluate_request_policy};
use stream::{describe_answer, is_event_stream, stream_back, whole_back};
use upstream::{AuthResolutionContext, resolve_upstream_auth};

/// Largest request body passed upstream (16 MiB).
const MAX_REQUEST_BYTES: usize = 16 * 1024 * 1024;

/// The `/mcp/gateway/{server}` router. The host merges it beside the MCP router, under
/// `http_guard`.
pub fn gateway_router(broker: Arc<McpOAuthBroker>) -> Router {
    let _ = broker.shared.set(Arc::downgrade(&broker));
    Router::new()
        .route("/mcp/gateway/{server}", axum::routing::any(serve_gateway))
        .with_state(broker)
}

/// [handle_gateway], and the sign-in card for an answer that asks for one.
async fn serve_gateway(
    State(broker): State<Arc<McpOAuthBroker>>,
    Path(server): Path<String>,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let grant = bearer_grant(&broker, &headers);
    let engine_session = headers.get("mcp-session-id").cloned();
    let mut resp = handle_gateway(&broker, &server, method, headers, body).await;
    if let (Some(grant), Some(engine)) = (&grant, &engine_session) {
        let sessions = &grant.session.upstream;
        sessions.route_back(engine, resp.headers_mut());
    }
    if let (Some(grant), Some(asks)) = (grant, resp.extensions_mut().remove::<AsksSignIn>()) {
        broker.sign_in_needed(SignInNeed {
            thread_id: grant.thread_id,
            server: grant.server,
            account_id: asks.account_id,
            missing_scope: asks.missing_scope,
        });
    }
    resp
}

fn bearer_grant(broker: &McpOAuthBroker, headers: &HeaderMap) -> Option<GatewayGrant> {
    let token = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    broker.gateway_grant(token.strip_prefix("Bearer ")?)
}

fn payload_has_method(payload: Option<&Value>, method: &str) -> bool {
    payload.is_some_and(|p| match p {
        Value::Object(o) => o.get("method").and_then(Value::as_str) == Some(method),
        Value::Array(arr) => arr
            .iter()
            .any(|i| i.get("method").and_then(Value::as_str) == Some(method)),
        _ => false,
    })
}

fn payload_returns_data(payload: Option<&Value>) -> bool {
    payload.is_some_and(|payload| {
        let item_returns_data = |item: &Value| {
            matches!(
                item.get("method").and_then(Value::as_str),
                Some(
                    "tools/call"
                        | "resources/read"
                        | "resources/list"
                        | "resources/templates/list"
                        | "prompts/get"
                        | "prompts/list"
                        | "completion/complete"
                )
            )
        };
        payload.as_array().map_or_else(
            || item_returns_data(payload),
            |a| a.iter().any(item_returns_data),
        )
    })
}

async fn handle_gateway(
    broker: &Arc<McpOAuthBroker>,
    server: &str,
    method: Method,
    mut headers: HeaderMap,
    body: Body,
) -> Response {
    let server = server.to_owned();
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
    let Some(grant) = bearer_grant(broker, &headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if grant.server != server {
        return refusal(
            StatusCode::FORBIDDEN,
            "mcp_gateway_wrong_server",
            "This token does not open that server.".into(),
        );
    }
    let shown = server_label(&server);
    let Some(limits) = broker.limits_for(&grant.thread_id, &server) else {
        return refusal(
            StatusCode::FORBIDDEN,
            "mcp_oauth_scope_denied",
            format!("This thread may not use the MCP server '{shown}'."),
        );
    };
    let settings = broker.settings.get();
    if matches!(
        settings.mcp_servers.get(&server),
        Some(goat2_contracts::McpServerConfig::Http { enabled: false, .. })
    ) {
        return refusal(
            StatusCode::FORBIDDEN,
            "mcp_gateway_server_disabled",
            format!("The MCP server '{shown}' is turned off in GOAT Settings."),
        );
    }
    if McpOAuthBroker::http_url(&settings, &server).as_deref() != Some(grant.upstream_url.as_str())
    {
        return refusal(
            StatusCode::FORBIDDEN,
            "mcp_gateway_server_changed",
            format!(
                "The MCP server '{shown}' changed since this session started; start a new turn."
            ),
        );
    }
    if goat2_contracts::contains_unresolved_secret_placeholder(&grant.upstream_url)
        || grant
            .headers
            .values()
            .any(|v| goat2_contracts::contains_unresolved_secret_placeholder(v))
        || grant
            .configured
            .as_deref()
            .is_some_and(|c| c.has_unresolved_placeholder())
    {
        return refusal(
            StatusCode::BAD_REQUEST,
            "mcp_gateway_unresolved_placeholder",
            format!(
                "The MCP server '{shown}' contains an unresolved secret placeholder and will not be contacted."
            ),
        );
    }
    if let Some(id) = McpOAuthBroker::renamed_google_server(&server, &grant.upstream_url) {
        return refusal(
            StatusCode::FORBIDDEN,
            "google_connector_renamed",
            format!(
                "'{shown}' is Google's '{id}' server under another name. Install '{id}' from GOAT's connector catalogue instead."
            ),
        );
    }
    let Ok(mut body) = axum::body::to_bytes(body, MAX_REQUEST_BYTES).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    // D5 & fail-whole JSON-RPC batch enforcement BEFORE any upstream dispatch.
    // Fail closed on malformed JSON, duplicate object keys, or case-variant call keys for POST or
    // non-empty request bodies, and unconditionally re-serialize canonical JSON bytes so upstream
    // always receives the exact payload policy inspected (never raw smuggled bytes).
    let mut parsed_json: Option<Value> = if body.is_empty() && method != Method::POST {
        None
    } else {
        match goat2_host_ports::connectors::scope::parse_json_no_duplicate_keys(&body) {
            Ok(v @ (Value::Object(_) | Value::Array(_))) => {
                if let Err(msg) =
                    goat2_host_ports::connectors::scope::validate_jsonrpc_call_keys(&v)
                {
                    return refusal(StatusCode::BAD_REQUEST, "invalid_json_rpc", msg.to_owned());
                }
                body = Bytes::from(v.to_string());
                Some(v)
            }
            _ => {
                return refusal(
                    StatusCode::BAD_REQUEST,
                    "invalid_json_rpc",
                    "MCP gateway request body must be a valid JSON-RPC object or batch array without duplicate keys."
                        .to_owned(),
                );
            }
        }
    };
    let session = grant.session.clone();
    // From here on the headers name the server's session, which may be a newer one than the engine's.
    let engine_session = if method == Method::DELETE {
        session.upstream.end(&mut headers);
        None
    } else {
        session.upstream.route(&mut headers)
    };
    // What the engine answers to a request of the server. Only one the gateway handed on has an answer.
    let answers = match &parsed_json {
        Some(Value::Array(items)) => items.iter().any(server_requests::is_answer),
        Some(message) => server_requests::is_answer(message),
        None => false,
    };
    if answers
        && !parsed_json
            .as_ref()
            .is_some_and(|message| server_requests::admit_answer(&session, message))
    {
        return refusal(
            StatusCode::BAD_REQUEST,
            "mcp_gateway_unexpected_answer",
            format!("'{shown}' has no open request with this id for the agent to answer."),
        );
    }
    // A goat_describe_tools call is a new tools/list request from here on, so every check and the sign-in apply to that.
    let mut described: Option<(Value, DescribeCall)> = None;
    if grant.short_lists && !session.describe_name_taken() {
        match &parsed_json {
            Some(Value::Array(items))
                if items
                    .iter()
                    .any(|i| tool_catalog::describe_call(i).is_some()) =>
            {
                return refusal(
                    StatusCode::BAD_REQUEST,
                    "invalid_json_rpc",
                    format!("Call '{}' on its own.", tool_catalog::DESCRIBE_TOOL),
                );
            }
            Some(message) => {
                described = tool_catalog::describe_call(message)
                    .and_then(|call| Some((message.get("id")?.clone(), call)));
            }
            None => {}
        }
    }
    if let Some((id, _)) = &described {
        parsed_json = Some(json!({"jsonrpc": "2.0", "id": id, "method": "tools/list"}));
    }
    if let Some(message) = parsed_json
        .as_mut()
        .filter(|m| m.get("method").and_then(Value::as_str) == Some("initialize"))
    {
        let prompts = broker.thread_prompts();
        let reach = prompts.map_or(PromptReach::Never, |p| p.reach(&grant.thread_id));
        server_requests::offer_capabilities(
            message,
            reach,
            prompts.is_some_and(|p| p.can_complete(&grant.thread_id, &server)),
        );
        body = Bytes::from(message.to_string());
    } else if (answers || described.is_some())
        && let Some(message) = &parsed_json
    {
        body = Bytes::from(message.to_string());
    }
    let requested_account = headers
        .get("x-goat-connector-account")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if requested_account
        .as_deref()
        .is_some_and(|id| !goat2_contracts::is_valid_connector_account_id(id))
    {
        return refusal(
            StatusCode::FORBIDDEN,
            "unknown_connector_account",
            format!("That is not an account of the MCP server '{shown}'."),
        );
    }
    let explicit_account_header = requested_account.is_some();
    let bot_bindings = limits.bindings;
    let policy_version = bot_bindings.as_ref().map(|b| b.policy_version).unwrap_or(0);
    // Resolve the single authoritative `(active_account, allow_legacy_fallback)` ONCE BEFORE
    // scope, D5, surface verification, and upstream token load so they can NEVER diverge.
    let active_account: Option<String> = if let Some(svc) = broker.connectors_service()
        && let Some(rec) = svc.registry.get(&server)
    {
        if let Some(ref req_acct) = requested_account
            && !rec.accounts.iter().any(|a| a.id == *req_acct)
        {
            return refusal(
                StatusCode::FORBIDDEN,
                "unknown_connector_account",
                format!("Account '{req_acct}' is not registered on connector '{shown}'."),
            );
        }
        requested_account.clone().or_else(|| {
            rec.accounts
                .iter()
                .find(|a| a.is_default)
                .or_else(|| rec.accounts.first())
                .map(|a| a.id.clone())
        })
    } else {
        requested_account.clone()
    };
    let allow_legacy_fallback = active_account.is_none();
    // P1-4: Fail closed if ConnectorService failed to initialize at startup.
    if broker.connectors_service().is_none() && broker.connectors_init_failed() {
        return refusal(
            StatusCode::SERVICE_UNAVAILABLE,
            "connectors_unavailable",
            "Connector policy runtime failed to initialize; refusing external MCP call fail-closed."
                .to_owned(),
        );
    }
    // P1-9: Pre-check connector enabled/consent state, Off scope, AND allowed_accounts BEFORE any
    // lazy upstream `tools/list` call AND on bodyless GET/DELETE requests too!
    if let Some(svc) = broker.connectors_service()
        && let Some(rec) = svc.registry.get(&server)
        && let goat2_host_ports::connectors::scope::ScopeDecision::Deny { code, message } =
            goat2_host_ports::connectors::scope::BotScopeEvaluator::precheck_connector_and_account(
                &rec,
                active_account.as_deref(),
                bot_bindings.as_ref(),
            )
    {
        return refusal(StatusCode::FORBIDDEN, code, message);
    }
    // The check above covers registered connectors. The bot's limits hold for any other server too, on every request.
    if !goat2_contracts::SessionScope::opens_server(
        bot_bindings.as_ref(),
        &server,
        active_account.as_deref(),
    ) {
        return refusal(
            StatusCode::FORBIDDEN,
            "connector_scope_off",
            format!("This bot may not use the MCP server '{shown}' with this account."),
        );
    }
    let list_of = ListOf {
        server: &server,
        account_id: active_account.as_deref(),
        url: &grant.upstream_url,
    };
    // Before anything reads the arguments, so that what is checked and approved is what is sent.
    if let Some(message) = parsed_json.as_mut()
        && broker.strip_internal_arguments(list_of, message)
    {
        body = Bytes::from(message.to_string());
    }
    let catalog_preset_id: Option<String> = broker
        .connectors_service()
        .and_then(|svc| svc.registry.get(&server))
        .and_then(|r| r.catalog_preset_id);
    // Before the approval tiers: auto review sends the arguments to a model.
    let workspace = match WorkspaceCall::of(
        broker,
        &grant,
        catalog_preset_id.as_deref(),
        &method,
        parsed_json.as_ref(),
    ) {
        Ok(call) => call,
        Err(resp) => return resp,
    };
    if let Some(call) = &workspace
        && let Err(denied) = call.check()
    {
        return denied;
    }
    // A thread that asks a Google Workspace or Microsoft 365 connector for content is marked before anything is sent
    // or resolved for it, so no later answer that repeats the content enters long-term memory.
    if goat2_host_ports::connectors::provenance::private_output::is_private_content_source(
        &server,
        Some(&grant.upstream_url),
        catalog_preset_id.as_deref(),
    ) && goat2_host_ports::connectors::provenance::private_output::can_return_content(
        parsed_json.as_ref(),
        headers.contains_key("last-event-id"),
    ) && let Some(svc) = broker.connectors_service()
    {
        svc.mark_private_output([grant.thread_id.as_str()]);
    }
    let rules = broker
        .connectors_service()
        .zip(parsed_json.as_ref())
        .map(|(svc, payload)| ApprovalRules::now(&svc, &server, payload));

    // The checks below read methods and tools, which an answer has none of.
    let PolicyOutcome {
        dispatch_receipts,
        standing,
        // Keep the declarative-connector mutation lock alive until this handler returns;
        // do not replace with `_` or `..` (that would release the lock before dispatch).
        held_changes: _held_changes,
        sends_stored_draft,
    } = if let Some(ref payload) = parsed_json
        && !answers
    {
        let policy_ctx = PolicyContext {
            broker,
            grant: &grant,
            server: &server,
            shown: &shown,
            headers: &headers,
            active_account: active_account.as_deref(),
            explicit_account_header,
            allow_legacy_fallback,
            bot_bindings: bot_bindings.as_ref(),
            policy_version,
            catalog_preset_id: catalog_preset_id.as_deref(),
            list_of,
        };
        match evaluate_request_policy(&policy_ctx, payload, &mut body).await {
            Ok(outcome) => outcome,
            Err(resp) => return resp,
        }
    } else {
        PolicyOutcome {
            dispatch_receipts: Vec::new(),
            standing: Vec::new(),
            held_changes: Vec::new(),
            sends_stored_draft: false,
        }
    };

    // No token or secret is read for a declarative connector whose definition is not the installed one.
    let declarative = match broker.declarative_connector(&server) {
        Ok(connector) => connector,
        Err(e) => return refusal(StatusCode::FORBIDDEN, e.code(), e.to_string()),
    };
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
    let UpstreamCredential {
        authorization,
        token,
        policy,
    } = match broker
        .upstream_credential(
            &server,
            &grant.upstream_url,
            active_account.as_deref(),
            allow_legacy_fallback,
            grant.configured.as_deref(),
            is_non_oauth_managed,
        )
        .await
    {
        Ok(credential) => credential,
        Err(TokenFailure::Refused(_)) => {
            return sign_in_required(&server, active_account.as_deref(), &body);
        }
        Err(TokenFailure::Transient) => return refresh_unavailable(&server),
        Err(TokenFailure::AuthModeConflict) => {
            return refusal(
                StatusCode::FORBIDDEN,
                "mcp_gateway_auth_mode_changed",
                format!(
                    "The sign-in settings of the MCP server '{shown}' changed since this session started; start a new turn."
                ),
            );
        }
    };
    // P1-1: Any external MCP tool call taints active runs on this thread with ExternalToolOutput
    // so untrusted MCP responses cannot trigger same-turn `connector.install` / `connector.uninstall`.
    if payload_has_method(parsed_json.as_ref(), "tools/call")
        && let Some(svc) = broker.connectors_service()
    {
        svc.provenance.record_thread_source(
            &grant.thread_id,
            goat2_host_ports::connectors::provenance::TurnProvenanceSource::ExternalToolOutput,
        );
    }
    let mut call = HostCall {
        broker: broker.clone(),
        grant: grant.clone(),
        account_id: active_account.clone(),
        needs_no_sign_in: is_non_oauth_managed,
        registered: broker
            .connectors_service()
            .is_some_and(|svc| svc.registry.get(&server).is_some()),
        headers: HostCall::session_headers(&headers),
    };
    let lost = broker.lost_call(list_of, parsed_json.as_ref());
    let up = Upstream {
        broker,
        grant: &grant,
        policy,
        method: &method,
        incoming: &headers,
        body: &body,
        declarative: declarative.as_ref(),
        lost: lost.as_ref(),
    };
    // A stored-draft send is never repeated: a person approved its content, which can change at the server.
    let repeatable = method == Method::POST
        && declarative.is_none()
        && !sends_stored_draft
        && parsed_json
            .as_ref()
            .is_some_and(session_recovery::may_repeat);
    let gate = ReplayGate {
        broker,
        grant: &grant,
        account_id: active_account.as_deref(),
        preset: catalog_preset_id.as_deref(),
        workspace: workspace.as_ref(),
        payload: parsed_json.as_ref().filter(|_| !answers),
        policy_version,
        rules,
        standing,
    };
    let mut chance = SecondChance {
        engine: engine_session.filter(|_| repeatable),
        headers: &headers,
        gate: &gate,
    };
    let returns_data = payload_returns_data(parsed_json.as_ref());
    // The request is fully prepared (address checked, client built) before any receipt is spent.
    let prepared = match up.prepare(authorization.as_deref()).await {
        Ok(req) => req,
        Err(resp) => return resp,
    };
    // Refused before the thread is marked: a call that is not sent brings nothing.
    if returns_data && broker.disconnect_unfinished(&server) {
        return access_not_recorded(&server, "this connector is being disconnected");
    }
    // The call passed every other check: mark the thread before any data can come back.
    if let Some(call) = &workspace
        && let Err(denied) = call.admit()
    {
        return denied;
    }
    if returns_data && let Err(error) = broker.record_google_access(&server, &grant.thread_id) {
        return access_not_recorded(&server, &error);
    }
    // Lane W2-B12: the one place approval receipts are consumed, all-or-nothing, right before
    // the prepared request leaves for the upstream server.
    if !dispatch_receipts.is_empty() {
        let Some(svc) = broker.connectors_service() else {
            return refusal(
                StatusCode::FORBIDDEN,
                "connectors_unavailable",
                "Connector policy service unavailable; refusing unverified external send fail-closed."
                    .to_owned(),
            );
        };
        if let Err(resp) = super::gateway_tiers::consume_at_dispatch(
            &svc,
            &dispatch_receipts,
            goat2_host_ports::connectors::ConnectorService::now_ms(),
        ) {
            return resp;
        }
    }
    let first = match up.dispatch(prepared).await {
        Ok(resp) => resp,
        Err(resp) => return resp,
    };
    let first = match chance
        .take(&up, &mut call, authorization.as_deref(), first)
        .await
    {
        Ok(resp) => resp,
        Err(resp) => return resp,
    };
    let auth_ctx = AuthResolutionContext {
        broker,
        grant: &grant,
        server: &server,
        shown: &shown,
        active_account: active_account.as_deref(),
        allow_legacy_fallback,
        policy,
        token: token.as_deref(),
        answers,
        parsed_json: parsed_json.as_ref(),
        body: &body,
    };
    let resp =
        match resolve_upstream_auth(&auth_ctx, &up, &mut chance, &mut call, &gate, first).await {
            Ok(resp) => resp,
            Err(resp) => return resp,
        };
    // Lane W2-B12: a tools/list answer never shows tools the person set to Blocked.
    let blocked = broker
        .connectors_service()
        .map(|svc| svc.tool_tiers.blocked_tool_names(&server))
        .unwrap_or_default();
    let lists_tools = payload_has_method(parsed_json.as_ref(), "tools/list");
    let blocked = if lists_tools { blocked } else { Vec::new() };
    if resp.status().is_success()
        && let Some(message) = parsed_json
            .as_ref()
            .filter(|m| m.get("method").and_then(Value::as_str) == Some("initialize"))
    {
        session
            .upstream
            .remember(resp.headers(), message.get("params"));
    }
    call.adopt_session(resp.headers());
    // An error of the server (a session it ended, above all) goes back as it is.
    if let Some((id, describe)) = described
        && resp.status().is_success()
    {
        return describe_answer(resp, &call, id, describe, &blocked).await;
    }
    // Only a request of its own is shortened, since the pages of a list are read one by one.
    let short_list = parsed_json
        .as_ref()
        .filter(|m| m.is_object() && lists_tools && grant.short_lists)
        .filter(|_| !session.describe_name_taken())
        .map(|m| m.pointer("/params/cursor").is_none_or(Value::is_null));
    let asked = requests_in(parsed_json.as_ref());
    let first_page = parsed_json
        .as_ref()
        .is_some_and(|m| m.is_object() && m.pointer("/params/cursor").is_none_or(Value::is_null));
    let filter = MessageFilter::new(
        call,
        asked,
        blocked,
        lists_tools.then_some(first_page),
        short_list,
        lost.clone(),
    );
    let event_stream = is_event_stream(&resp);
    match workspace {
        // A quota answer is read whole, whatever the server calls it.
        Some(call) if event_stream && resp.status() != StatusCode::TOO_MANY_REQUESTS => {
            call.stream_back(resp, filter)
        }
        None if event_stream => stream_back(resp, filter),
        workspace => whole_back(resp, filter, workspace, lost.as_ref()).await,
    }
}
