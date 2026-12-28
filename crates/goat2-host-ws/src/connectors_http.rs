//! Local-UI, Owner-Phone, and Peer HTTP routes for Personal Extensible Bot Connectors (Phase 1).
//!
//! Security Invariants:
//! - Local-UI router mounted in `auth_routing_router` behind `http_guard` + constant-time `ui_token`
//!   Bearer verification before reading any body (`+0` lines in `crates/goat2-host/src/`).
//! - Owner-Phone router mounted in `ws/phone.rs` behind `require_owner_phone_account_access`
//!   (rejects `TemporaryWeb` and untrusted phones; preserves single-hop invariant).
//! - Every GET and POST response (both success and error) carries `Cache-Control: no-store`,
//!   `Pragma: no-cache`, and `X-Content-Type-Options: nosniff`.
//! - Vault secret writes are strictly write-only and NEVER echo secret material back.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use goat2_contracts::{
    CONNECTORS_APPROVAL_DECIDE_PATH, CONNECTORS_INSTALL_PATH, CONNECTORS_OAUTH_COMPLETE_PATH,
    CONNECTORS_OAUTH_LOGIN_PATH, CONNECTORS_OAUTH_REVOKE_PATH, CONNECTORS_RESTART_PATH,
    CONNECTORS_SNAPSHOT_PATH, CONNECTORS_STANDING_GRANT_REVOKE_PATH, CONNECTORS_UNINSTALL_PATH,
    CONNECTORS_UPDATE_PATH, CONNECTORS_VAULT_SECRET_PATH, ConnectorAccountRef,
    ConnectorApprovalDecisionRequest, ConnectorOnboardingState, ConnectorPlacement, ConnectorTier,
    is_valid_connector_account_id, is_valid_connector_id,
};
use goat2_host_ports::connectors::ConnectorService;
use goat2_host_ports::connectors::catalog::{find_catalog_entry, reserves_server_name};
use goat2_host_ports::connectors::declarative::TemplateConfig;
use goat2_host_ports::connectors::provenance::ApprovalActor;
use goat2_host_ports::connectors::registry::RegistryError;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::account_http::{
    attach_no_store_headers, attach_origin_cors, auth_ok, cors_preflight_response, json_response,
    read_bounded_body,
};
use crate::api::WsHost;
use crate::http_guard::HttpGuard;
use crate::peer_http_proxy::{PeerHttpRequest, proxy_peer_http, valid_machine_id};

#[path = "connectors_import_http.rs"]
mod import;
#[cfg(test)]
#[path = "connectors_import_http_tests.rs"]
mod import_tests;
#[path = "google_workspace_marks_http.rs"]
mod marks;
#[path = "connectors_oauth_http.rs"]
mod oauth;
#[path = "google_ai_transfer_http.rs"]
pub(crate) mod transfer;

pub use import::{CONNECTORS_IMPORT_PATH, CONNECTORS_TEMPLATES_PATH};

pub const PEER_CONNECTORS_SNAPSHOT_PATH: &str = "/peer/connectors/snapshot";
pub const CONNECTORS_BOTS_PATH: &str = "/api/connectors/bots";
pub const CONNECTORS_BOT_SCOPE_PATH: &str = "/api/connectors/bot-scope";
const MAX_BODY_BYTES: usize = 64 * 1024;
const PEER_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone)]
struct ConnectorsHttpState {
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    /// `Some` for local-UI router (`ui_token` checked); `None` for owner-phone router (already
    /// gated by `require_owner_phone_account_access`) or peer router (`ManageSettings`).
    ui_token: Option<String>,
    http_guard: Option<HttpGuard>,
    /// Verified loopback HTTP port of this running host (used for OAuth redirect URI on the phone
    /// router without attaching `HttpGuard` or CORS).
    bound_port: Option<u16>,
    live_secrets: Arc<
        std::sync::Mutex<
            std::collections::BTreeMap<String, goat2_secret_redaction::LiveSecretGroup>,
        >,
    >,
}

/// Local-UI router mounted in `auth_routing_router`.
pub fn router(
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    ui_token: String,
    http_guard: HttpGuard,
) -> Router {
    let state = ConnectorsHttpState {
        host,
        data_dir,
        ui_token: Some(ui_token),
        http_guard: Some(http_guard),
        bound_port: None,
        live_secrets: Arc::default(),
    };
    Router::new()
        .route(
            CONNECTORS_SNAPSHOT_PATH,
            get(get_snapshot).options(preflight_get),
        )
        .route(
            CONNECTORS_INSTALL_PATH,
            post(post_install).options(preflight_post),
        )
        .route(
            CONNECTORS_IMPORT_PATH,
            post(import::post_import).options(preflight_post),
        )
        .route(
            CONNECTORS_TEMPLATES_PATH,
            get(import::get_templates).options(preflight_get),
        )
        .route(
            CONNECTORS_UPDATE_PATH,
            post(post_update).options(preflight_post),
        )
        .route(
            CONNECTORS_UNINSTALL_PATH,
            post(post_uninstall).options(preflight_post),
        )
        .route(
            CONNECTORS_RESTART_PATH,
            post(post_restart).options(preflight_post),
        )
        .route(
            CONNECTORS_STANDING_GRANT_REVOKE_PATH,
            post(post_revoke_grant).options(preflight_post),
        )
        .route(
            CONNECTORS_APPROVAL_DECIDE_PATH,
            post(post_decide_approval).options(preflight_post),
        )
        .route(
            goat2_contracts::CONNECTORS_TOOL_TIER_PATH,
            post(post_tool_tier).options(preflight_post),
        )
        .route(
            goat2_contracts::CONNECTORS_DEFAULT_WRITE_TIER_PATH,
            post(post_default_write_tier).options(preflight_post),
        )
        .route(
            goat2_contracts::CONNECTORS_BOT_READONLY_ALLOW_REVOKE_PATH,
            post(post_revoke_bot_read_only_allow).options(preflight_post),
        )
        .route(
            CONNECTORS_VAULT_SECRET_PATH,
            post(post_vault_secret).options(preflight_post),
        )
        .route(CONNECTORS_BOTS_PATH, get(get_bots).options(preflight_get))
        .route(
            CONNECTORS_BOT_SCOPE_PATH,
            post(post_bot_scope).options(preflight_post),
        )
        .route(
            goat2_contracts::GOOGLE_AI_TRANSFER_CONSENT_PATH,
            post(transfer::post_consent).options(preflight_post),
        )
        .route(
            goat2_contracts::GOOGLE_AI_TRANSFER_PAID_KEY_PATH,
            post(transfer::post_paid_key).options(preflight_post),
        )
        .route(
            goat2_contracts::GOOGLE_WORKSPACE_MARKS_PATH,
            get(marks::get_marks).options(preflight_get),
        )
        .route(
            goat2_contracts::GOOGLE_WORKSPACE_MARK_REVIEW_PATH,
            post(marks::post_review).options(preflight_post),
        )
        .with_state(state)
}

/// Owner-phone router mounted inside `ws/phone.rs` behind `require_owner_phone_account_access`.
pub fn phone_router(host: Arc<dyn WsHost>, data_dir: PathBuf) -> Router {
    phone_router_with_bound_port(host, data_dir, None)
}

/// Owner-phone router with an explicit loopback `bound_port` (resolved via
/// [crate::ws::phone::live_host_bound_port] in `pen_service.rs` / `ws/phone.rs`), keeping
/// `http_guard: None` (zero CORS) while allowing stock hosts to initiate OAuth logins over Pen.
pub fn phone_router_with_bound_port(
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    bound_port: Option<u16>,
) -> Router {
    let state = ConnectorsHttpState {
        host,
        data_dir,
        ui_token: None,
        http_guard: None,
        bound_port: bound_port.filter(|&port| port != 0),
        live_secrets: Arc::default(),
    };
    Router::new()
        .route(CONNECTORS_SNAPSHOT_PATH, get(get_snapshot))
        .route(CONNECTORS_BOTS_PATH, get(get_bots))
        .route(CONNECTORS_BOT_SCOPE_PATH, post(post_bot_scope))
        .route(CONNECTORS_UPDATE_PATH, post(post_update))
        .route(
            CONNECTORS_STANDING_GRANT_REVOKE_PATH,
            post(post_revoke_grant),
        )
        .route(CONNECTORS_APPROVAL_DECIDE_PATH, post(post_decide_approval))
        .route(
            goat2_contracts::CONNECTORS_TOOL_TIER_PATH,
            post(post_tool_tier),
        )
        .route(
            goat2_contracts::CONNECTORS_DEFAULT_WRITE_TIER_PATH,
            post(post_default_write_tier),
        )
        .route(
            goat2_contracts::CONNECTORS_BOT_READONLY_ALLOW_REVOKE_PATH,
            post(post_revoke_bot_read_only_allow),
        )
        .route(CONNECTORS_VAULT_SECRET_PATH, post(post_vault_secret))
        .route(
            goat2_contracts::GOOGLE_AI_TRANSFER_CONSENT_PATH,
            post(transfer::post_consent),
        )
        .route(
            goat2_contracts::GOOGLE_AI_TRANSFER_PAID_KEY_PATH,
            post(transfer::post_paid_key),
        )
        .route(
            goat2_contracts::GOOGLE_WORKSPACE_MARKS_PATH,
            get(marks::get_marks),
        )
        .route(
            goat2_contracts::GOOGLE_WORKSPACE_MARK_REVIEW_PATH,
            post(marks::post_review),
        )
        .route(
            CONNECTORS_OAUTH_LOGIN_PATH,
            post(oauth::post_phone_oauth_login),
        )
        .route(
            CONNECTORS_OAUTH_COMPLETE_PATH,
            post(oauth::post_phone_oauth_complete),
        )
        .route(
            CONNECTORS_OAUTH_REVOKE_PATH,
            post(oauth::post_phone_oauth_revoke),
        )
        .with_state(state)
}

/// Peer read router mounted behind `PeerCapability::ManageSettings` for `?scopeMachine=`.
pub fn peer_snapshot_router(host: Arc<dyn WsHost>, data_dir: PathBuf) -> Router {
    let state = ConnectorsHttpState {
        host,
        data_dir,
        ui_token: None,
        http_guard: None,
        bound_port: None,
        live_secrets: Arc::default(),
    };
    Router::new()
        .route(PEER_CONNECTORS_SNAPSHOT_PATH, get(get_local_snapshot_only))
        .with_state(state)
}

async fn preflight_get(State(s): State<ConnectorsHttpState>, headers: HeaderMap) -> Response {
    match &s.http_guard {
        Some(g) => cors_preflight_response(g, &headers, "GET, OPTIONS", "Authorization"),
        None => StatusCode::NO_CONTENT.into_response(),
    }
}

async fn preflight_post(State(s): State<ConnectorsHttpState>, headers: HeaderMap) -> Response {
    match &s.http_guard {
        Some(g) => {
            cors_preflight_response(g, &headers, "POST, OPTIONS", "Authorization, Content-Type")
        }
        None => StatusCode::NO_CONTENT.into_response(),
    }
}

fn finish(s: &ConnectorsHttpState, headers: &HeaderMap, mut resp: Response) -> Response {
    attach_no_store_headers(&mut resp);
    if let Some(g) = &s.http_guard {
        attach_origin_cors(g, headers, &mut resp);
    }
    resp
}

fn check_auth(s: &ConnectorsHttpState, headers: &HeaderMap) -> Result<(), Box<Response>> {
    if let Some(token) = &s.ui_token
        && !auth_ok(headers, token)
    {
        return Err(Box::new(finish(
            s,
            headers,
            json_response(
                StatusCode::UNAUTHORIZED,
                json!({ "code": "unauthorized", "message": "Missing or invalid host UI bearer token." }),
            ),
        )));
    }
    Ok(())
}

async fn read_json<T: serde::de::DeserializeOwned>(
    s: &ConnectorsHttpState,
    headers: &HeaderMap,
    body: Body,
) -> Result<T, Response> {
    let bytes = read_bounded_body(headers, body, MAX_BODY_BYTES)
        .await
        .map_err(|r| finish(s, headers, *r))?;
    serde_json::from_slice::<T>(&bytes).map_err(|_| {
        finish(
            s,
            headers,
            json_response(
                StatusCode::BAD_REQUEST,
                json!({ "code": "invalid_json", "message": "Invalid JSON request body." }),
            ),
        )
    })
}

fn service_or_503(
    s: &ConnectorsHttpState,
    headers: &HeaderMap,
) -> Result<Arc<ConnectorService>, Box<Response>> {
    s.host.connectors_service().ok_or_else(|| {
        Box::new(finish(
            s,
            headers,
            json_response(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({ "code": "connectors_unavailable", "message": "Connector service unavailable." }),
            ),
        ))
    })
}

fn machine_param(query: Option<&str>) -> Option<String> {
    url::form_urlencoded::parse(query.unwrap_or("").as_bytes())
        .find(|(k, _)| k == "machine")
        .map(|(_, v)| v.into_owned())
        .filter(|m| valid_machine_id(m))
}

fn raw_machine_param(query: Option<&str>) -> Option<String> {
    url::form_urlencoded::parse(query.unwrap_or("").as_bytes())
        .find(|(k, _)| k == "machine")
        .map(|(_, v)| v.into_owned())
}

fn reject_remote_mutation(
    s: &ConnectorsHttpState,
    headers: &HeaderMap,
    query: Option<&str>,
) -> Result<(), Box<Response>> {
    if let Some(raw_machine) = raw_machine_param(query) {
        if !valid_machine_id(&raw_machine) {
            return Err(Box::new(finish(
                s,
                headers,
                json_response(
                    StatusCode::BAD_REQUEST,
                    json!({
                        "code": "invalid_machine_id",
                        "message": "Invalid machine identifier."
                    }),
                ),
            )));
        }
        let is_local = s
            .host
            .this_machine()
            .is_some_and(|m| m.node_id == raw_machine);
        if !is_local {
            return Err(Box::new(finish(
                s,
                headers,
                json_response(
                    StatusCode::FORBIDDEN,
                    json!({
                        "code": "remote_mutation_unsupported",
                        "message": "Connector mutations apply only to the local host; switch scope to This machine or manage connectors on that host directly."
                    }),
                ),
            )));
        }
    }
    Ok(())
}

/// For another host. It asks on its own behalf, so no client capability comes with it.
async fn get_local_snapshot_only(
    State(s): State<ConnectorsHttpState>,
    headers: HeaderMap,
) -> Response {
    local_snapshot(s, headers, None).await
}

async fn local_snapshot(
    s: ConnectorsHttpState,
    headers: HeaderMap,
    query: Option<&str>,
) -> Response {
    let svc = match service_or_503(&s, &headers) {
        Ok(v) => v,
        Err(r) => return *r,
    };
    let machine_id = s
        .host
        .this_machine()
        .map(|m| m.node_id)
        .unwrap_or_else(|| "local".to_owned());
    let channels = s.host.connector_channel_summaries();
    let mut snap = svc.snapshot(machine_id, true, Some(channels));
    let states = s.host.google_ai_transfer_states();
    snap.google_ai_transfer = states.default;
    snap.google_ai_transfer_per_bot = (!states.per_bot.is_empty()).then_some(states.per_bot);
    snap.google_ai_transfer_per_provider =
        (!states.per_provider.is_empty()).then_some(states.per_provider);
    snap.google_disconnect_purge_supported =
        crate::google_disconnect_http::purge_supported(&*s.host, query);
    if let Some(oauth) = s.host.mcp_oauth_api() {
        snap.needs_reauth_or_disconnect_purge = snap
            .connectors
            .iter()
            .filter(|connector| oauth.needs_reauth_or_disconnect(&connector.id))
            .map(|connector| connector.id.clone())
            .collect();
    }
    if let Some(api) = s.host.mcp_oauth_api() {
        snap.own_client_ids = snap
            .catalog
            .iter()
            .filter(|entry| entry.requires_app_registration)
            .filter(|entry| {
                api.has_sealed_connector_secret(&format!(
                    "connector-vault-{}-oauth_client_id",
                    entry.id
                ))
            })
            .map(|entry| entry.id.clone())
            .collect();
    }
    finish(&s, &headers, json_response(StatusCode::OK, json!(snap)))
}

async fn get_bots(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&s, &headers) {
        return *r;
    }
    if let Err(r) = reject_remote_mutation(&s, &headers, query.as_deref()) {
        return *r;
    }
    let bots: Vec<Value> = s
        .host
        .bots()
        .into_iter()
        .filter(|b| b.archived_at.is_none())
        .map(|b| {
            json!({
                "botId": b.bot_id,
                "name": b.name,
                "role": b.role,
                "connectors": b.connectors,
            })
        })
        .collect();
    finish(
        &s,
        &headers,
        json_response(StatusCode::OK, json!({ "bots": bots })),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BotScopeUpdateRequest {
    bot_id: String,
    #[serde(default)]
    connectors: Option<goat2_contracts::BotConnectorBindings>,
    #[serde(default)]
    connector_id: Option<String>,
    #[serde(default)]
    access: Option<goat2_contracts::ConnectorAccessLevel>,
    /// Optional list of Pen 2 peer node IDs explicitly authorized on this executing host to
    /// invoke remote connectors on behalf of `bot_id`.
    #[serde(default)]
    authorized_peer_node_ids: Option<Vec<String>>,
}

async fn post_bot_scope(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(r) = check_auth(&s, &headers) {
        return *r;
    }
    if let Err(r) = reject_remote_mutation(&s, &headers, query.as_deref()) {
        return *r;
    }
    let req: BotScopeUpdateRequest = match read_json(&s, &headers, body).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let has_scope_fields =
        req.connectors.is_some() || req.connector_id.is_some() || req.access.is_some();
    if req.authorized_peer_node_ids.is_some() && has_scope_fields {
        return finish(
            &s,
            &headers,
            json_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "code": "mixed_bot_scope_and_peer_update",
                    "message": "Update bot connector scope and authorizedPeerNodeIds in separate requests."
                }),
            ),
        );
    }
    if let Some(peers) = req.authorized_peer_node_ids.as_ref() {
        if let Err(err) =
            goat2_host_ports::connectors::peer_proxy::PeerMcpProxyPool::validate_peer_node_ids(
                peers,
            )
        {
            return finish(
                &s,
                &headers,
                json_response(
                    StatusCode::BAD_REQUEST,
                    json!({ "code": "invalid_peer_binding", "message": err }),
                ),
            );
        }
        if !s
            .host
            .bots()
            .into_iter()
            .any(|b| b.bot_id.as_str() == req.bot_id)
        {
            return finish(
                &s,
                &headers,
                json_response(
                    StatusCode::NOT_FOUND,
                    json!({ "code": "bot_not_found", "message": "Bot not found." }),
                ),
            );
        }
        let svc = match service_or_503(&s, &headers) {
            Ok(v) => v,
            Err(r) => return *r,
        };
        if let Err(err) = svc.proxy_pool.set_bot_authorized_peers(&req.bot_id, peers) {
            return finish(
                &s,
                &headers,
                json_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    json!({ "code": "peer_binding_persist_failed", "message": err }),
                ),
            );
        }
        return finish(
            &s,
            &headers,
            json_response(StatusCode::OK, json!({ "ok": true })),
        );
    }
    let merged_bindings = if let Some(explicit) = req.connectors {
        explicit
    } else if let (Some(connector_id), Some(access)) = (req.connector_id, req.access) {
        let Some(bot) = s
            .host
            .bots()
            .into_iter()
            .find(|b| b.bot_id.as_str() == req.bot_id)
        else {
            return finish(
                &s,
                &headers,
                json_response(
                    StatusCode::NOT_FOUND,
                    json!({ "code": "bot_not_found", "message": "Bot not found." }),
                ),
            );
        };
        let mut bindings = bot
            .connectors
            .unwrap_or(goat2_contracts::BotConnectorBindings {
                default_access: goat2_contracts::ConnectorAccessLevel::ReadWrite,
                policy_version: 0,
                connectors: std::collections::BTreeMap::new(),
            });
        bindings.policy_version = bindings.policy_version.saturating_add(1);
        let entry =
            bindings
                .connectors
                .entry(connector_id)
                .or_insert(goat2_contracts::BotConnectorGrant {
                    access,
                    allowed_accounts: None,
                    allowed_tools: None,
                    approval_override: None,
                });
        entry.access = access;
        bindings
    } else {
        return finish(
            &s,
            &headers,
            json_response(
                StatusCode::BAD_REQUEST,
                json!({ "code": "invalid_request", "message": "Provide connectors, connectorId + access, or authorizedPeerNodeIds." }),
            ),
        );
    };
    let rid = format!("conn-bot-scope-{}", uuid::Uuid::new_v4().simple());
    let frame = goat2_contracts::ClientFrame::UpdateBot {
        default_work_machine_id: None,
        fast_routing: None,
        cache_policy: None,
        req_id: rid.clone(),
        client_request_id: rid,
        bot_id: goat2_contracts::BotId::from(req.bot_id.as_str()),
        machine: None,
        name: None,
        purpose: None,
        face: None,
        default_model_selection: None,
        instructions: None,
        exclude_shared_memory: None,
        capabilities: None,
        approved_fallbacks: None,
        runtime_mode: None,
        final_confirm: None,
        tools: None,
        connectors: Some(merged_bindings),
        expected_pool_owner: None,
    };
    match s.host.command(frame).await {
        Ok(val) => finish(
            &s,
            &headers,
            json_response(StatusCode::OK, json!({ "ok": true, "bot": val.bot })),
        ),
        Err(err) => finish(
            &s,
            &headers,
            json_response(
                StatusCode::BAD_REQUEST,
                json!({ "code": err.reason, "message": err.message }),
            ),
        ),
    }
}

async fn get_snapshot(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_auth(&s, &headers) {
        return *r;
    }
    if let Some(machine) = machine_param(query.as_deref()) {
        let is_local = s.host.this_machine().is_some_and(|m| m.node_id == machine);
        if !is_local {
            // Phone router enforces single-hop: only desktop/web local-UI forwards `?machine=`.
            if s.ui_token.is_none() {
                return finish(
                    &s,
                    &headers,
                    json_response(
                        StatusCode::FORBIDDEN,
                        json!({ "code": "phone_single_hop_only", "message": "Mobile clients query their paired host directly." }),
                    ),
                );
            }
            return match proxy_peer_http(
                &*s.host,
                &machine,
                PeerHttpRequest {
                    method: "GET",
                    path_and_query: PEER_CONNECTORS_SNAPSHOT_PATH,
                    content_type: None,
                    body: &[],
                    max_response_bytes: 512 * 1024,
                    timeout: PEER_TIMEOUT,
                },
            )
            .await
            {
                Ok(resp) => {
                    let body_val = serde_json::from_slice::<Value>(&resp.body)
                        .unwrap_or_else(|_| json!({ "code": "remote_error" }));
                    finish(&s, &headers, json_response(resp.status, body_val))
                }
                Err(_) => finish(
                    &s,
                    &headers,
                    json_response(
                        StatusCode::SERVICE_UNAVAILABLE,
                        json!({ "code": "remote_unavailable", "message": "Remote machine unreachable." }),
                    ),
                ),
            };
        }
    }
    local_snapshot(s, headers, query.as_deref()).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstallRequest {
    preset_id: String,
    #[serde(default)]
    machine_id: Option<String>,
    /// What a declarative connector needs from the person: an address for a template, a tenant for Microsoft 365.
    #[serde(default)]
    config: Option<TemplateConfig>,
}

async fn post_install(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(r) = check_auth(&s, &headers) {
        return *r;
    }
    if let Err(r) = reject_remote_mutation(&s, &headers, query.as_deref()) {
        return *r;
    }
    let req: InstallRequest = match read_json(&s, &headers, body).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let svc = match service_or_503(&s, &headers) {
        Ok(v) => v,
        Err(r) => return *r,
    };
    if goat2_host_ports::connectors::catalog::find_catalog_entry(&req.preset_id)
        .is_some_and(|entry| entry.unavailable_reason.is_some())
    {
        return finish(
            &s,
            &headers,
            json_response(
                StatusCode::BAD_REQUEST,
                json!({ "code": "connector_unavailable", "message": "This app cannot be connected yet." }),
            ),
        );
    }
    let taken = import::configured_servers(&s);
    if find_catalog_entry(&req.preset_id).is_some_and(|e| e.tier == ConnectorTier::Tier2Declarative)
    {
        if req
            .machine_id
            .as_deref()
            .is_some_and(|m| !m.trim().is_empty())
        {
            return finish(
                &s,
                &headers,
                json_response(
                    StatusCode::BAD_REQUEST,
                    json!({
                        "code": "machine_not_supported",
                        "message": "This connector runs on the machine it is installed on. Install it from that machine.",
                    }),
                ),
            );
        }
        let config = req.config.unwrap_or_default();
        let response = match svc.install_builtin(&req.preset_id, &config, &taken) {
            Ok(record) => import::register(&s, &svc, record).await,
            Err(refusal) => import::refusal_response(&refusal),
        };
        return finish(&s, &headers, response);
    }
    // A server the person configured before GOAT had a connector of this name is not replaced.
    if taken.contains(&req.preset_id)
        && !reserves_server_name(&req.preset_id)
        && svc.registry.get(&req.preset_id).is_none()
    {
        return finish(
            &s,
            &headers,
            json_response(
                StatusCode::CONFLICT,
                json!({
                    "code": "name_in_use",
                    "message": format!("An MCP server named '{}' is configured. Rename or remove it first.", req.preset_id),
                }),
            ),
        );
    }
    let placement = match req.machine_id {
        Some(m) if !m.trim().is_empty() => ConnectorPlacement::MachineBound { machine_id: m },
        _ => ConnectorPlacement::RemoteUrl,
    };
    let before = svc.registry.get(&req.preset_id);
    match svc.install_from_catalog_human(&req.preset_id, placement) {
        Ok(rec) => {
            // P1-5: Register the MCP server in host `settings.mcp_servers` synchronously; if
            // upsert fails, roll back the registry install and return the error to the UI.
            if let Some(server) = mcp_server_input_for_record(&rec) {
                let rid = format!("conn-install-{}", uuid::Uuid::new_v4().simple());
                if let Err(err) = s
                    .host
                    .command(goat2_contracts::ClientFrame::UpsertMcpServer {
                        req_id: rid.clone(),
                        client_request_id: rid,
                        name: rec.id.clone(),
                        server,
                        machine: None,
                    })
                    .await
                {
                    let undone = match before {
                        Some(before) => svc.registry.upsert(before).map(drop),
                        None => svc.registry.remove(&rec.id).map(drop),
                    };
                    if let Err(rm_err) = undone {
                        tracing::error!(connector = %rec.id, %rm_err, "failed to roll back connector install after MCP upsert failure");
                    }
                    return finish(
                        &s,
                        &headers,
                        transfer::save_failure(&err, "mcp_upsert_failed"),
                    );
                }
            }
            finish(
                &s,
                &headers,
                json_response(StatusCode::OK, json!({ "connector": rec })),
            )
        }
        Err(RegistryError::NotInstallable(id)) => finish(
            &s,
            &headers,
            json_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "code": "builtin_integration_not_installable",
                    "message": format!("'{id}' is a built-in GOAT integration; configure it from Settings instead of installing a duplicate external MCP server."),
                }),
            ),
        ),
        Err(err) => finish(
            &s,
            &headers,
            json_response(
                StatusCode::BAD_REQUEST,
                json!({ "code": "install_failed", "message": err.to_string() }),
            ),
        ),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateRequest {
    connector_id: String,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    reconsent: bool,
    #[serde(default)]
    expected_surface_hash: Option<String>,
    #[serde(default)]
    custom_instructions: Option<String>,
    #[serde(default)]
    account_action: Option<AccountAction>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum AccountAction {
    #[serde(rename_all = "camelCase")]
    AddOrRename { account_id: String, label: String },
    #[serde(rename_all = "camelCase")]
    SetDefault { account_id: String },
    #[serde(rename_all = "camelCase")]
    Remove { account_id: String },
}

async fn post_update(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(r) = check_auth(&s, &headers) {
        return *r;
    }
    if let Err(r) = reject_remote_mutation(&s, &headers, query.as_deref()) {
        return *r;
    }
    let req: UpdateRequest = match read_json(&s, &headers, body).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let svc = match service_or_503(&s, &headers) {
        Ok(v) => v,
        Err(r) => return *r,
    };
    let Some(mut rec) = svc.registry.get(&req.connector_id) else {
        return finish(
            &s,
            &headers,
            json_response(
                StatusCode::NOT_FOUND,
                json!({ "code": "not_found", "message": "Connector not found." }),
            ),
        );
    };
    if req.reconsent {
        if rec.onboarding_state == ConnectorOnboardingState::PendingApproval {
            return finish(
                &s,
                &headers,
                json_response(
                    StatusCode::FORBIDDEN,
                    json!({ "code": "approval_required", "message": "Approve the pending install preview before re-consenting." }),
                ),
            );
        }
        let Some(expected_hash) = req
            .expected_surface_hash
            .as_deref()
            .map(str::trim)
            .filter(|h| !h.is_empty())
        else {
            return finish(
                &s,
                &headers,
                json_response(
                    StatusCode::BAD_REQUEST,
                    json!({ "code": "missing_surface_hash", "message": "expectedSurfaceHash is required for re-consent." }),
                ),
            );
        };
        return match svc
            .registry
            .record_human_reconsent(&req.connector_id, expected_hash)
        {
            Ok(updated) => {
                svc.mark_cached_tools_consented(&req.connector_id, expected_hash);
                finish(
                    &s,
                    &headers,
                    json_response(StatusCode::OK, json!({ "connector": updated })),
                )
            }
            Err(
                err @ (goat2_host_ports::connectors::registry::RegistryError::NotNeedsReconsent(_)
                | goat2_host_ports::connectors::registry::RegistryError::SurfaceHashMismatch {
                    ..
                }),
            ) => finish(
                &s,
                &headers,
                json_response(
                    StatusCode::CONFLICT,
                    json!({ "code": "reconsent_conflict", "message": err.to_string() }),
                ),
            ),
            Err(err) => finish(
                &s,
                &headers,
                json_response(
                    StatusCode::BAD_REQUEST,
                    json!({ "code": "reconsent_failed", "message": err.to_string() }),
                ),
            ),
        };
    }
    let enabled_changed = req.enabled.is_some();
    if let Some(enabled) = req.enabled {
        // Cannot activate a PendingApproval draft via generic update; use human approval endpoint.
        if enabled && rec.onboarding_state == ConnectorOnboardingState::PendingApproval {
            return finish(
                &s,
                &headers,
                json_response(
                    StatusCode::FORBIDDEN,
                    json!({ "code": "approval_required", "message": "Approve the pending install preview before enabling." }),
                ),
            );
        }
        rec.enabled = enabled;
        if !enabled {
            svc.proxy_pool.evict_connector(&rec.id);
        }
    }
    if let Some(instr) = req.custom_instructions {
        let trimmed = instr.trim().to_owned();
        rec.custom_instructions = (!trimmed.is_empty()).then_some(trimmed);
    }
    if let Some(act) = req.account_action {
        match act {
            AccountAction::AddOrRename { account_id, label } => {
                if !is_valid_connector_account_id(&account_id) {
                    return finish(
                        &s,
                        &headers,
                        json_response(
                            StatusCode::BAD_REQUEST,
                            json!({ "code": "invalid_account_id", "message": "Invalid account ID." }),
                        ),
                    );
                }
                if let Some(existing) = rec.accounts.iter_mut().find(|a| a.id == account_id) {
                    existing.label = label;
                } else {
                    let is_first = rec.accounts.is_empty();
                    rec.accounts.push(ConnectorAccountRef {
                        id: account_id,
                        label,
                        auth_kind: "oauth".to_owned(),
                        is_default: is_first,
                        needs_sign_in: true,
                    });
                }
            }
            AccountAction::SetDefault { account_id } => {
                for a in &mut rec.accounts {
                    a.is_default = a.id == account_id;
                }
            }
            AccountAction::Remove { account_id } => {
                // P1-10: Revoke the removed account's sealed OAuth record fail-closed BEFORE
                // removing metadata so re-adding the same ID can never resurrect old tokens.
                if let Some(api) = s.host.mcp_oauth_api()
                    && let Err(err) = api.revoke_account(&rec.id, Some(&account_id)).await
                {
                    return finish(
                        &s,
                        &headers,
                        json_response(
                            StatusCode::CONFLICT,
                            json!({
                                "code": "oauth_revoke_failed",
                                "message": err.message()
                            }),
                        ),
                    );
                }
                // Reload onboarding/health state written by `revoke_account` so removing the last
                // signed-in account never attempts to re-upsert stale `Connected` state.
                if let Some(latest) = svc.registry.get(&rec.id) {
                    rec.onboarding_state = latest.onboarding_state;
                    rec.health = latest.health;
                    rec.health_detail = latest.health_detail;
                }
                rec.accounts.retain(|a| a.id != account_id);
                svc.proxy_pool.evict_account(&rec.id, &account_id);
            }
        }
    }
    // P1-6: Use `PatchMcpServer` when toggling `enabled` so existing user headers & env secrets
    // are NEVER wiped out by an empty-map upsert.
    if enabled_changed {
        let rid = format!("conn-toggle-{}", uuid::Uuid::new_v4().simple());
        if let Err(err) = s
            .host
            .command(goat2_contracts::ClientFrame::PatchMcpServer {
                req_id: rid.clone(),
                client_request_id: rid,
                name: rec.id.clone(),
                enabled: Some(rec.enabled),
                remove_keys: Vec::new(),
                machine: None,
            })
            .await
            && err.code != goat2_contracts::AgentSurfaceErrorCode::NotFound
        {
            return finish(
                &s,
                &headers,
                transfer::save_failure(&err, "mcp_sync_failed"),
            );
        }
    }
    match svc.registry.upsert(rec) {
        Ok(updated) => finish(
            &s,
            &headers,
            json_response(StatusCode::OK, json!({ "connector": updated })),
        ),
        Err(err) => finish(
            &s,
            &headers,
            json_response(
                StatusCode::BAD_REQUEST,
                json!({ "code": "update_failed", "message": err.to_string() }),
            ),
        ),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConnectorIdRequest {
    connector_id: String,
}

async fn post_uninstall(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(r) = check_auth(&s, &headers) {
        return *r;
    }
    if let Err(r) = reject_remote_mutation(&s, &headers, query.as_deref()) {
        return *r;
    }
    let req: ConnectorIdRequest = match read_json(&s, &headers, body).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let svc = match service_or_503(&s, &headers) {
        Ok(v) => v,
        Err(r) => return *r,
    };
    // P1-6: Propagate OAuth revoke failure so uninstall never deletes registry while live tokens stay.
    if let Some(api) = s.host.mcp_oauth_api()
        && let Err(code) = api.revoke(&req.connector_id).await
        && code != goat2_contracts::McpOAuthErrorCode::NotHttpServer
    {
        return finish(
            &s,
            &headers,
            json_response(
                StatusCode::CONFLICT,
                json!({ "code": "oauth_revoke_failed", "message": code.message() }),
            ),
        );
    }
    // A record that cannot be read may have been a declarative one, so its secrets and package go too.
    let declarative = svc.registry.is_corrupt(&req.connector_id)
        || svc
            .registry
            .get(&req.connector_id)
            .is_some_and(|rec| rec.tier == ConnectorTier::Tier2Declarative);
    if declarative
        && let Some(api) = s.host.mcp_oauth_api()
        && let Err(code) = api.remove_connector_install_secrets(&req.connector_id)
    {
        return finish(
            &s,
            &headers,
            json_response(
                StatusCode::CONFLICT,
                json!({ "code": "secret_remove_failed", "message": code.message() }),
            ),
        );
    }
    // P1-5: Clean up MCP server settings, proxy slots, and registry together.
    let rid = format!("conn-uninstall-{}", uuid::Uuid::new_v4().simple());
    if let Err(err) = s
        .host
        .command(goat2_contracts::ClientFrame::RemoveMcpServer {
            req_id: rid.clone(),
            client_request_id: rid,
            name: req.connector_id.clone(),
            machine: None,
        })
        .await
        && err.code != goat2_contracts::AgentSurfaceErrorCode::NotFound
    {
        return finish(
            &s,
            &headers,
            json_response(
                StatusCode::BAD_REQUEST,
                json!({ "code": "mcp_remove_failed", "message": err.message }),
            ),
        );
    }
    svc.proxy_pool.evict_connector(&req.connector_id);
    svc.health.reset(&req.connector_id);
    let preset = svc
        .registry
        .get(&req.connector_id)
        .and_then(|record| record.catalog_preset_id);
    let google = preset.unwrap_or_else(|| req.connector_id.clone());
    let removed = if declarative {
        svc.remove_declarative(&req.connector_id)
    } else {
        svc.registry.remove(&req.connector_id)
    };
    match removed {
        Ok(removed) => {
            let mut answer = json!({ "removed": removed });
            if goat2_contracts::google_workspace_connector(&google).is_some() {
                // Only the confirmed disconnect deletes conversation data (google_disconnect_http).
                answer["purged"] = json!(false);
                answer["remainingDataPendingPurge"] = json!(
                    svc.google_purges
                        .unpurged()
                        .iter()
                        .any(|pending| pending.connector_id == google)
                );
            }
            finish(&s, &headers, json_response(StatusCode::OK, answer))
        }
        Err(err) => finish(
            &s,
            &headers,
            json_response(
                StatusCode::BAD_REQUEST,
                json!({ "code": "uninstall_failed", "message": err.to_string() }),
            ),
        ),
    }
}

async fn post_restart(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(r) = check_auth(&s, &headers) {
        return *r;
    }
    if let Err(r) = reject_remote_mutation(&s, &headers, query.as_deref()) {
        return *r;
    }
    let req: ConnectorIdRequest = match read_json(&s, &headers, body).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let svc = match service_or_503(&s, &headers) {
        Ok(v) => v,
        Err(r) => return *r,
    };
    let Some(rec) = svc.registry.get(&req.connector_id) else {
        return finish(
            &s,
            &headers,
            json_response(
                StatusCode::NOT_FOUND,
                json!({ "code": "not_found", "message": "Connector not found." }),
            ),
        );
    };
    if !rec.enabled || rec.onboarding_state == ConnectorOnboardingState::PendingApproval {
        return finish(
            &s,
            &headers,
            json_response(
                StatusCode::FORBIDDEN,
                json!({ "code": "connector_not_approved", "message": "Unapproved or disabled connector cannot be restarted." }),
            ),
        );
    }
    let evicted = svc.proxy_pool.evict_connector(&req.connector_id);
    svc.health.reset(&req.connector_id);
    finish(
        &s,
        &headers,
        json_response(
            StatusCode::OK,
            json!({ "restarted": true, "evictedSlots": evicted }),
        ),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RevokeGrantRequest {
    grant_id: String,
}

async fn post_revoke_grant(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(r) = check_auth(&s, &headers) {
        return *r;
    }
    if let Err(r) = reject_remote_mutation(&s, &headers, query.as_deref()) {
        return *r;
    }
    let req: RevokeGrantRequest = match read_json(&s, &headers, body).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let svc = match service_or_503(&s, &headers) {
        Ok(v) => v,
        Err(r) => return *r,
    };
    match svc.standing_grants.revoke_grant(&req.grant_id) {
        Ok(revoked) => finish(
            &s,
            &headers,
            json_response(StatusCode::OK, json!({ "revoked": revoked })),
        ),
        Err(err) => finish(
            &s,
            &headers,
            json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({ "code": "revoke_failed", "message": err.to_string() }),
            ),
        ),
    }
}

/// Lane W2-B12: a 400 for a policy choice the host does not allow (nothing changed).
fn policy_400(err: &goat2_host_ports::connectors::tool_policy::ToolPolicyError) -> Response {
    let status = match err {
        goat2_host_ports::connectors::tool_policy::ToolPolicyError::Io(_) => {
            StatusCode::INTERNAL_SERVER_ERROR
        }
        _ => StatusCode::BAD_REQUEST,
    };
    json_response(
        status,
        json!({ "code": err.code(), "message": err.to_string() }),
    )
}

/// `POST /api/connectors/tool-tiers`: set or clear one per-tool approval tier.
async fn post_tool_tier(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(r) = check_auth(&s, &headers) {
        return *r;
    }
    if let Err(r) = reject_remote_mutation(&s, &headers, query.as_deref()) {
        return *r;
    }
    let req: goat2_contracts::ConnectorToolTierUpdateRequest =
        match read_json(&s, &headers, body).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    let svc = match service_or_503(&s, &headers) {
        Ok(v) => v,
        Err(r) => return *r,
    };
    match svc.set_tool_tier(&req.connector_id, &req.tool_name, req.tier) {
        Ok(()) => finish(
            &s,
            &headers,
            json_response(StatusCode::OK, json!({ "updated": true })),
        ),
        Err(err) => finish(&s, &headers, policy_400(&err)),
    }
}

/// `POST /api/connectors/default-write-tier`: the tier of write tools without their own.
async fn post_default_write_tier(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(r) = check_auth(&s, &headers) {
        return *r;
    }
    if let Err(r) = reject_remote_mutation(&s, &headers, query.as_deref()) {
        return *r;
    }
    let req: goat2_contracts::ConnectorDefaultWriteTierRequest =
        match read_json(&s, &headers, body).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    let svc = match service_or_503(&s, &headers) {
        Ok(v) => v,
        Err(r) => return *r,
    };
    match svc.tool_tiers.set_default_write_tier(req.tier) {
        Ok(()) => finish(
            &s,
            &headers,
            json_response(StatusCode::OK, json!({ "updated": true })),
        ),
        Err(err) => finish(&s, &headers, policy_400(&err)),
    }
}

/// `POST /api/connectors/bot-readonly-allows/revoke`: remove one exact per-bot allow.
async fn post_revoke_bot_read_only_allow(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(r) = check_auth(&s, &headers) {
        return *r;
    }
    if let Err(r) = reject_remote_mutation(&s, &headers, query.as_deref()) {
        return *r;
    }
    let req: goat2_contracts::BotReadOnlyAllowRevokeRequest =
        match read_json(&s, &headers, body).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    let svc = match service_or_503(&s, &headers) {
        Ok(v) => v,
        Err(r) => return *r,
    };
    match svc.bot_read_only_allows.revoke(&req) {
        Ok(revoked) => finish(
            &s,
            &headers,
            json_response(StatusCode::OK, json!({ "revoked": revoked })),
        ),
        Err(err) => finish(&s, &headers, policy_400(&err)),
    }
}

async fn post_decide_approval(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(r) = check_auth(&s, &headers) {
        return *r;
    }
    if let Err(r) = reject_remote_mutation(&s, &headers, query.as_deref()) {
        return *r;
    }
    let req: ConnectorApprovalDecisionRequest = match read_json(&s, &headers, body).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let svc = match service_or_503(&s, &headers) {
        Ok(v) => v,
        Err(r) => return *r,
    };
    let now = ConnectorService::now_ms();
    // Lane W2-B12: a scope the card does not offer is a 400 before anything is consumed.
    if let Err(err) = svc.validate_decision_scope(&req.approval_id, req.approve, req.scope, now) {
        return finish(
            &s,
            &headers,
            json_response(
                StatusCode::BAD_REQUEST,
                json!({ "code": "approval_scope_not_offered", "message": err.to_string() }),
            ),
        );
    }
    match svc.decide_approval_with_scope(
        ApprovalActor::AuthenticatedHuman,
        &req.approval_id,
        &req.approval_hash,
        req.approve,
        now,
        req.scope,
    ) {
        Ok(outcome) => {
            // P1-5: If an InstallPreview was approved, register its MCP server in settings too.
            if let goat2_host_ports::connectors::provenance::ApprovalOutcome::Approved {
                connector_id,
                preview,
                ..
            } = &outcome
            {
                match preview.as_ref() {
                    goat2_contracts::ConnectorApprovalPreview::InstallPreview { .. } => {
                        if let Some(mut rec) = svc.registry.get(connector_id)
                            && let Some(server) = mcp_server_input_for_record(&rec)
                        {
                            let rid = format!("conn-approve-{}", uuid::Uuid::new_v4().simple());
                            if let Err(err) = s
                                .host
                                .command(goat2_contracts::ClientFrame::UpsertMcpServer {
                                    req_id: rid.clone(),
                                    client_request_id: rid,
                                    name: rec.id.clone(),
                                    server,
                                    machine: None,
                                })
                                .await
                            {
                                // P1-6 / A2-P1-3: Do not discard approved-install upsert errors;
                                // disable and propagate any persistence failure honestly.
                                rec.enabled = false;
                                rec.onboarding_state = ConnectorOnboardingState::Failed;
                                rec.health = goat2_contracts::ConnectorHealthStatus::Refused;
                                rec.health_detail = Some(err.message.clone());
                                if let Err(persist_err) = svc.registry.upsert(rec) {
                                    tracing::error!(connector = %connector_id, %persist_err, "failed persisting disabled fallback state after MCP upsert failure");
                                }
                                let (status, mut body) =
                                    transfer::save_failure_body(&err, "mcp_upsert_failed");
                                body["decided"] = json!(true);
                                body["approved"] = json!(false);
                                return finish(&s, &headers, json_response(status, body));
                            }
                        }
                    }
                    goat2_contracts::ConnectorApprovalPreview::DraftToSend {
                        approval_id,
                        connector_id,
                        account_id,
                        effective_payload_hash,
                        policy_version,
                        ..
                    } => {
                        // P1-1: Execute the exact stored immutable Draft->Send payload ONCE upon
                        // clicking "Approve & send" (consuming its single-use receipt atomically).
                        if let Some(dispatch) = svc.take_pending_draft_dispatch(approval_id, now) {
                            let Some(api) = s.host.mcp_oauth_api() else {
                                return finish(
                                    &s,
                                    &headers,
                                    json_response(
                                        StatusCode::SERVICE_UNAVAILABLE,
                                        json!({
                                            "code": "oauth_unavailable",
                                            "message": "OAuth broker unavailable to dispatch approved send.",
                                            "decided": true,
                                            "approved": true,
                                            "sent": false
                                        }),
                                    ),
                                );
                            };
                            if !svc.consume_dispatch_receipt_for_approval(
                                approval_id,
                                &dispatch.thread_id,
                                account_id,
                                connector_id,
                                effective_payload_hash,
                                *policy_version,
                                now,
                            ) {
                                return finish(
                                    &s,
                                    &headers,
                                    json_response(
                                        StatusCode::CONFLICT,
                                        json!({
                                            "code": "receipt_already_consumed",
                                            "message": "Approval receipt was already consumed or expired.",
                                            "decided": true,
                                            "approved": true,
                                            "sent": false
                                        }),
                                    ),
                                );
                            }
                            return match api.execute_approved_draft_send(&dispatch).await {
                                Ok(result) => finish(
                                    &s,
                                    &headers,
                                    json_response(
                                        StatusCode::OK,
                                        json!({
                                            "decided": true,
                                            "approved": true,
                                            "sent": true,
                                            "result": result
                                        }),
                                    ),
                                ),
                                Err(err) => finish(
                                    &s,
                                    &headers,
                                    json_response(
                                        StatusCode::BAD_GATEWAY,
                                        json!({
                                            "code": "draft_send_dispatch_failed",
                                            "message": err,
                                            "decided": true,
                                            "approved": true,
                                            "sent": false
                                        }),
                                    ),
                                ),
                            };
                        } else {
                            return finish(
                                &s,
                                &headers,
                                json_response(
                                    StatusCode::CONFLICT,
                                    json!({
                                        "code": "draft_dispatch_missing",
                                        "message": "Approved Draft-to-Send dispatch envelope was missing or expired; refusing silent success.",
                                        "decided": true,
                                        "approved": true,
                                        "sent": false
                                    }),
                                ),
                            );
                        }
                    }
                    // Lane W2-B12: approving an external-action card issued a single-use receipt
                    // bound to its request id (and the exact allow or grant its scope asked for);
                    // the agent's identical retry spends it at dispatch.
                    goat2_contracts::ConnectorApprovalPreview::ExternalAction {
                        request_id,
                        ..
                    } => {
                        return finish(
                            &s,
                            &headers,
                            json_response(
                                StatusCode::OK,
                                json!({
                                    "decided": true,
                                    "approved": true,
                                    "requestId": request_id,
                                    "scope": req.scope,
                                }),
                            ),
                        );
                    }
                }
            }
            finish(
                &s,
                &headers,
                json_response(
                    StatusCode::OK,
                    json!({ "decided": true, "approved": matches!(outcome, goat2_host_ports::connectors::provenance::ApprovalOutcome::Approved { .. }) }),
                ),
            )
        }
        Err(err) => finish(
            &s,
            &headers,
            json_response(
                StatusCode::CONFLICT,
                json!({ "code": "approval_refused", "message": err.to_string() }),
            ),
        ),
    }
}

fn mcp_server_input_for_record(
    rec: &goat2_contracts::ConnectorManifestRecord,
) -> Option<goat2_contracts::McpServerInput> {
    let goat2_contracts::ConnectorTierSpec::Mcp {
        url, command, args, ..
    } = &rec.spec
    else {
        return None;
    };
    if let Some(url) = url {
        Some(goat2_contracts::McpServerInput::Http {
            enabled: rec.enabled,
            url: url.clone(),
            headers: std::collections::BTreeMap::new(),
        })
    } else {
        command
            .as_ref()
            .map(|cmd| goat2_contracts::McpServerInput::Stdio {
                enabled: rec.enabled,
                command: cmd.clone(),
                args: args.clone(),
                env: std::collections::BTreeMap::new(),
            })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultSecretRequest {
    connector_id: String,
    slot_name: String,
    value: String,
}

async fn post_vault_secret(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(r) = check_auth(&s, &headers) {
        return *r;
    }
    if let Err(r) = reject_remote_mutation(&s, &headers, query.as_deref()) {
        return *r;
    }
    let req: VaultSecretRequest = match read_json(&s, &headers, body).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    if !is_valid_connector_id(&req.connector_id)
        || req.slot_name.trim().is_empty()
        || !req
            .slot_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        || req.value.is_empty()
    {
        return finish(
            &s,
            &headers,
            json_response(
                StatusCode::BAD_REQUEST,
                json!({ "code": "invalid_secret_input", "message": "Invalid connector secret slot or empty value." }),
            ),
        );
    }
    let key = match s.host.connectors_service() {
        Some(svc) => match svc.vault_key(&req.connector_id, &req.slot_name) {
            Ok(key) => key,
            Err(e) => {
                return finish(
                    &s,
                    &headers,
                    json_response(
                        StatusCode::BAD_REQUEST,
                        json!({ "code": e.code(), "message": e.to_string() }),
                    ),
                );
            }
        },
        None => format!("connector-vault-{}-{}", req.connector_id, req.slot_name),
    };
    // P1-11: Seal BYO client secrets and connector vault secrets under the OS keychain / master
    // key via McpOAuthApi (AES-256-GCM, fail-closed if store locked), never plaintext file store.
    if let Some(api) = s.host.mcp_oauth_api() {
        if let Err(err) = api.save_sealed_connector_secret(&key, req.value.as_bytes()) {
            let status = if err == goat2_contracts::McpOAuthErrorCode::StoreLocked {
                StatusCode::LOCKED
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            return finish(
                &s,
                &headers,
                json_response(
                    status,
                    json!({ "code": "vault_write_failed", "message": err.message() }),
                ),
            );
        }
    } else {
        let Ok(store) = goat2_host_secrets::mcp_oauth_store::McpOAuthTokenStore::open(&s.data_dir)
        else {
            return finish(
                &s,
                &headers,
                json_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    json!({ "code": "vault_unavailable", "message": "Sealed secret store could not be opened." }),
                ),
            );
        };
        if let Err(err) = store.save_sealed_connector_secret(&key, req.value.as_bytes()) {
            let status = if err.kind() == "locked" {
                StatusCode::LOCKED
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            return finish(
                &s,
                &headers,
                json_response(
                    status,
                    json!({ "code": "vault_write_failed", "message": err.to_string() }),
                ),
            );
        }
    }
    // Register all 3 wire encodings of this secret for live redaction; replacing a slot drops and
    // zeroizes the previous LiveSecretGroup.
    if let Some(group) = goat2_secret_redaction::register_live_secret_variants(&req.value) {
        let mut live = s.live_secrets.lock().unwrap_or_else(|e| e.into_inner());
        live.insert(key, group);
    }
    let declarative = s
        .host
        .connectors_service()
        .and_then(|svc| svc.registry.get(&req.connector_id))
        .is_some_and(|rec| rec.tier == ConnectorTier::Tier2Declarative);
    if declarative {
        import::verify(&s, &req.connector_id).await;
    }
    // Strictly write-only: never echo `req.value` back.
    finish(
        &s,
        &headers,
        json_response(
            StatusCode::OK,
            json!({ "stored": true, "connectorId": req.connector_id, "slotName": req.slot_name }),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_guard::{HttpGuard, HttpGuardConfig};
    use goat2_contracts::{ConnectorPlacement, ConnectorsSnapshot};
    use goat2_host_ports::connectors::provenance::{TurnProvenance, TurnProvenanceSource};
    use std::collections::HashSet;

    pub(super) struct FakeConnectorsHost {
        pub(super) svc: Arc<ConnectorService>,
        pub(super) store: Arc<dyn goat2_host_store::ThreadStore>,
        pub(super) bots: std::sync::Mutex<Vec<goat2_contracts::BotProfile>>,
        pub(super) upserted_mcp: std::sync::Mutex<Vec<(String, bool)>>,
        pub(super) patched_mcp: std::sync::Mutex<Vec<(String, Option<bool>)>>,
        pub(super) removed_mcp: std::sync::Mutex<Vec<String>>,
        pub(super) settings: goat2_contracts::HostSettings,
        pub(super) oauth: Option<Arc<dyn goat2_host_ports::mcp_oauth::McpOAuthApi>>,
        /// The settings cannot be saved.
        pub(super) refuses_servers: bool,
    }

    #[async_trait::async_trait]
    impl WsHost for FakeConnectorsHost {
        fn connectors_service(&self) -> Option<Arc<ConnectorService>> {
            Some(self.svc.clone())
        }
        fn mcp_oauth_api(&self) -> Option<Arc<dyn goat2_host_ports::mcp_oauth::McpOAuthApi>> {
            self.oauth.clone()
        }
        fn ui_token(&self) -> String {
            "tok-secret".to_owned()
        }
        fn store(&self) -> Arc<dyn goat2_host_store::ThreadStore> {
            self.store.clone()
        }
        fn bots(&self) -> Vec<goat2_contracts::BotProfile> {
            self.bots.lock().unwrap().clone()
        }
        fn watch_cards(
            &self,
        ) -> tokio::sync::broadcast::Receiver<goat2_host_ports::api::CardUpdate> {
            tokio::sync::broadcast::channel(1).1
        }
        fn watch_thread(
            &self,
            _: &goat2_contracts::ThreadId,
        ) -> (
            tokio::sync::broadcast::Receiver<goat2_host_ports::api::ThreadLive>,
            Vec<goat2_host_ports::api::StreamingItem>,
        ) {
            (tokio::sync::broadcast::channel(1).1, Vec::new())
        }
        fn live_streams(&self, _: &goat2_contracts::ThreadId, _: &[u64]) -> HashSet<u64> {
            HashSet::new()
        }
        fn running_items(
            &self,
            _: &goat2_contracts::ThreadId,
        ) -> Vec<Arc<goat2_contracts::TurnItem>> {
            Vec::new()
        }
        fn item_is_running(
            &self,
            _: &goat2_contracts::ThreadId,
            _: &Arc<goat2_contracts::TurnItem>,
        ) -> bool {
            false
        }
        async fn command(
            &self,
            frame: goat2_contracts::ClientFrame,
        ) -> Result<goat2_contracts::CommandValue, goat2_contracts::CommandError> {
            match frame {
                goat2_contracts::ClientFrame::UpsertMcpServer { .. } if self.refuses_servers => {
                    Err(goat2_contracts::CommandError {
                        code: goat2_contracts::AgentSurfaceErrorCode::Unavailable,
                        reason: "settings_not_saved".into(),
                        message: "Settings could not be saved.".into(),
                        retryable: true,
                        details: None,
                    })
                }
                goat2_contracts::ClientFrame::UpsertMcpServer { name, server, .. } => {
                    let enabled = match server {
                        goat2_contracts::McpServerInput::Http { enabled, .. }
                        | goat2_contracts::McpServerInput::Stdio { enabled, .. } => enabled,
                    };
                    self.upserted_mcp.lock().unwrap().push((name, enabled));
                    Ok(goat2_contracts::CommandValue::default())
                }
                goat2_contracts::ClientFrame::PatchMcpServer { name, enabled, .. } => {
                    self.patched_mcp.lock().unwrap().push((name, enabled));
                    Ok(goat2_contracts::CommandValue::default())
                }
                goat2_contracts::ClientFrame::RemoveMcpServer { name, .. } => {
                    self.removed_mcp.lock().unwrap().push(name);
                    Ok(goat2_contracts::CommandValue::default())
                }
                goat2_contracts::ClientFrame::UpdateBot {
                    bot_id, connectors, ..
                } => {
                    let mut guard = self.bots.lock().unwrap();
                    if let Some(bot) = guard.iter_mut().find(|b| b.bot_id == bot_id) {
                        if let Some(bindings) = connectors {
                            bot.connectors = Some(bindings);
                        }
                        Ok(goat2_contracts::CommandValue::default())
                    } else {
                        Err(goat2_contracts::CommandError {
                            code: goat2_contracts::AgentSurfaceErrorCode::NotFound,
                            reason: "bot_not_found".into(),
                            message: "Bot not found.".into(),
                            retryable: false,
                            details: None,
                        })
                    }
                }
                _ => Err(goat2_contracts::CommandError {
                    code: goat2_contracts::AgentSurfaceErrorCode::InvalidRequest,
                    reason: "unsupported".into(),
                    message: "unsupported".into(),
                    retryable: false,
                    details: None,
                }),
            }
        }
        fn watch_projects(
            &self,
        ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
            Ok(tokio::sync::watch::channel(Vec::new()).1)
        }
        fn watch_project_clones(
            &self,
        ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
            tokio::sync::watch::channel(Vec::new()).1
        }
        fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
            tokio::sync::watch::channel(self.settings.clone()).1
        }
        fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
            tokio::sync::watch::channel(0).1
        }
        fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
            tokio::sync::watch::channel(0).1
        }
    }

    pub(super) async fn serve(app: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        format!("http://{addr}")
    }

    fn assert_no_store(resp: &reqwest::Response) {
        assert_eq!(
            resp.headers()
                .get(reqwest::header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );
        assert_eq!(
            resp.headers()
                .get("x-content-type-options")
                .and_then(|v| v.to_str().ok()),
            Some("nosniff")
        );
    }

    /// The fake host keeps the trait's default answer (503), so 503 means the command was reached.
    #[tokio::test]
    async fn ai_transfer_commands_need_the_ui_token_and_are_not_peer_routes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (lane_store, _) =
            goat2_host_store::LaneAStore::open_unsynced(dir.path()).expect("store");
        let host: Arc<dyn WsHost> = Arc::new(FakeConnectorsHost {
            svc: ConnectorService::open(dir.path()).expect("open connector service"),
            store: Arc::new(lane_store),
            bots: std::sync::Mutex::new(Vec::new()),
            upserted_mcp: std::sync::Mutex::new(Vec::new()),
            patched_mcp: std::sync::Mutex::new(Vec::new()),
            removed_mcp: std::sync::Mutex::new(Vec::new()),
            settings: Default::default(),
            oauth: None,
            refuses_servers: false,
        });
        let guard = HttpGuard::new(HttpGuardConfig::base(Some(41234), false));
        let data_dir = dir.path().to_path_buf();
        let ui = serve(router(
            host.clone(),
            data_dir.clone(),
            "tok-secret".to_owned(),
            guard,
        ))
        .await;
        let phone = serve(phone_router(host.clone(), data_dir.clone())).await;
        let peer = serve(peer_snapshot_router(host, data_dir)).await;
        let client = reqwest::Client::new();
        for (path, body) in [
            (
                goat2_contracts::GOOGLE_AI_TRANSFER_CONSENT_PATH,
                json!({"connectorId":"gmail","fingerprint":"f","consented":true}),
            ),
            (
                goat2_contracts::GOOGLE_AI_TRANSFER_PAID_KEY_PATH,
                json!({"providerInstanceId":"antigravity","fingerprint":"f","attested":true}),
            ),
            (
                goat2_contracts::GOOGLE_WORKSPACE_MARK_REVIEW_PATH,
                json!({"threadId":"thr_1","clear":["gmail"]}),
            ),
        ] {
            let post = |base: &str, query: &str, token: Option<&str>| {
                let mut request = client.post(format!("{base}{path}{query}")).json(&body);
                if let Some(token) = token {
                    request = request.bearer_auth(token);
                }
                async move { request.send().await.unwrap() }
            };
            assert_eq!(post(&ui, "", None).await.status(), 401, "{path}");
            assert_eq!(post(&ui, "", Some("wrong")).await.status(), 401, "{path}");
            let reached = post(&ui, "", Some("tok-secret")).await;
            assert_eq!(reached.status(), 503, "{path}");
            assert_no_store(&reached);
            let remote = post(
                &ui,
                "?machine=11111111-1111-4111-8111-111111111111",
                Some("tok-secret"),
            );
            assert_eq!(remote.await.status(), 403, "{path}");
            // The owner-phone check wraps this router where it is mounted (ws/phone.rs).
            assert_eq!(post(&phone, "", None).await.status(), 503, "{path}");
            assert_eq!(post(&peer, "", None).await.status(), 404, "{path}");
        }
    }

    /// The list is one person's state at this moment: no answer of it is stored, refusals included.
    #[tokio::test]
    async fn the_list_of_marked_chats_is_never_stored() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (lane_store, _) =
            goat2_host_store::LaneAStore::open_unsynced(dir.path()).expect("store");
        let host: Arc<dyn WsHost> = Arc::new(FakeConnectorsHost {
            svc: ConnectorService::open(dir.path()).expect("open connector service"),
            store: Arc::new(lane_store),
            bots: std::sync::Mutex::new(Vec::new()),
            upserted_mcp: std::sync::Mutex::new(Vec::new()),
            patched_mcp: std::sync::Mutex::new(Vec::new()),
            removed_mcp: std::sync::Mutex::new(Vec::new()),
            settings: Default::default(),
            oauth: None,
            refuses_servers: false,
        });
        let guard = HttpGuard::new(HttpGuardConfig::base(Some(41234), false));
        let data_dir = dir.path().to_path_buf();
        let token = "tok-secret".to_owned();
        let ui = serve(router(host.clone(), data_dir.clone(), token, guard)).await;
        let phone = serve(phone_router(host.clone(), data_dir.clone())).await;
        let peer = serve(peer_snapshot_router(host, data_dir)).await;
        let path = goat2_contracts::GOOGLE_WORKSPACE_MARKS_PATH;
        let far = "?machine=11111111-1111-4111-8111-111111111111";
        for (base, query, token, status) in [
            (&ui, "", "tok-secret", 200),
            (&ui, "", "wrong", 401),
            (&ui, far, "tok-secret", 403),
            (&ui, "?machine=not%20an%20id", "tok-secret", 400),
            (&phone, "", "", 200),
        ] {
            let request = reqwest::Client::new().get(format!("{base}{path}{query}"));
            let answer = request.bearer_auth(token).send().await.unwrap();
            assert_eq!(answer.status(), status, "{query}");
            assert_no_store(&answer);
        }
        let from_peer = reqwest::get(format!("{peer}{path}")).await.unwrap();
        assert_eq!(from_peer.status(), 404);
    }

    /// The peer request does not say which model gets the answer.
    #[tokio::test]
    async fn another_machine_cannot_call_a_google_workspace_connector() {
        use crate::peer_mcp_proxy::{AuthenticatedPeerNode, peer_router};
        let dir = tempfile::tempdir().expect("tempdir");
        let (lane_store, _) =
            goat2_host_store::LaneAStore::open_unsynced(dir.path()).expect("store");
        let svc = ConnectorService::open(dir.path()).expect("open connector service");
        for preset in ["gmail", "google-drive", "notion"] {
            let mut rec = svc
                .install_from_catalog_human(preset, ConnectorPlacement::RemoteUrl)
                .unwrap();
            // A connector whose own name says nothing.
            rec.id = format!("work-{}", preset.len());
            svc.registry.upsert(rec).unwrap();
        }
        let host: Arc<dyn WsHost> = Arc::new(FakeConnectorsHost {
            svc,
            store: Arc::new(lane_store),
            bots: std::sync::Mutex::new(Vec::new()),
            upserted_mcp: std::sync::Mutex::new(Vec::new()),
            patched_mcp: std::sync::Mutex::new(Vec::new()),
            removed_mcp: std::sync::Mutex::new(Vec::new()),
            settings: Default::default(),
            oauth: None,
            refuses_servers: false,
        });
        let peer = axum::Extension(AuthenticatedPeerNode("node-1".into()));
        let base = serve(peer_router(host).layer(peer)).await;
        for (id, code) in [
            ("gmail", "google_ai_transfer_blocked"),
            ("google-drive", "google_ai_transfer_blocked"),
            ("work-5", "google_ai_transfer_blocked"),
            ("work-12", "google_ai_transfer_blocked"),
            // Any other connector goes on to the checks after this one.
            ("notion", "connector_scope_off"),
            ("work-6", "connector_scope_off"),
        ] {
            let resp = reqwest::Client::new()
                .post(format!("{base}/peer/mcp/proxy/{id}"))
                .json(&json!({"payload":{"jsonrpc":"2.0","id":1,"method":"tools/list"}}))
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), 403, "{id}");
            let body: Value = resp.json().await.unwrap();
            assert_eq!(body["code"], code, "{id}");
        }
    }

    #[tokio::test]
    async fn connectors_http_sets_no_store_on_get_post_2xx_and_4xx_and_never_echoes_secrets() {
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = ConnectorService::open(dir.path()).expect("open connector service");
        let (lane_store, _) =
            goat2_host_store::LaneAStore::open_unsynced(dir.path()).expect("store");
        let store: Arc<dyn goat2_host_store::ThreadStore> = Arc::new(lane_store);
        let sample_bot: goat2_contracts::BotProfile = serde_json::from_value(json!({
            "botId": "bot-scout",
            "name": "Scout",
            "purpose": "Test bot",
            "face": { "shape": "round", "color": "slate", "goat": false },
            "role": "member",
            "sessionThreadId": "thr-scout",
            "defaultModelSelection": { "instanceId": "codex", "model": "gpt-6.1-sol" }
        }))
        .expect("sample bot");
        let fake_host = Arc::new(FakeConnectorsHost {
            svc: svc.clone(),
            store,
            bots: std::sync::Mutex::new(vec![sample_bot]),
            upserted_mcp: std::sync::Mutex::new(Vec::new()),
            patched_mcp: std::sync::Mutex::new(Vec::new()),
            removed_mcp: std::sync::Mutex::new(Vec::new()),
            settings: Default::default(),
            oauth: None,
            refuses_servers: false,
        });
        let host: Arc<dyn WsHost> = fake_host.clone();
        let guard = HttpGuard::new(HttpGuardConfig::base(Some(41234), false));
        let base = serve(router(
            host.clone(),
            dir.path().to_path_buf(),
            "tok-secret".to_owned(),
            guard,
        ))
        .await;
        let client = reqwest::Client::new();

        // 401 unauthorized still carries Cache-Control: no-store
        let unauth = client
            .get(format!("{base}{CONNECTORS_SNAPSHOT_PATH}"))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);
        assert_no_store(&unauth);

        // 200 GET snapshot carries no-store and Wave 1 catalog
        let snap_resp = client
            .get(format!("{base}{CONNECTORS_SNAPSHOT_PATH}"))
            .bearer_auth("tok-secret")
            .send()
            .await
            .unwrap();
        assert_eq!(snap_resp.status(), reqwest::StatusCode::OK);
        assert_no_store(&snap_resp);
        let snap: ConnectorsSnapshot = snap_resp.json().await.unwrap();
        assert!(snap.bot_connector_scopes_supported);
        assert!(snap.catalog.iter().any(|c| c.id == "gmail"));
        assert!(snap.catalog.iter().any(|c| c.id == "apple-apps"));
        assert!(snap.catalog.iter().all(|c| {
            !c.default_url
                .as_deref()
                .unwrap_or("")
                .contains("githubcopilot.com")
        }));
        // GitHub belongs to Settings > Source Control, so App Connections never lists it.
        assert!(snap.catalog.iter().all(|c| c.id != "github"));
        let platforms: Vec<&str> = snap.channels.iter().map(|c| c.platform.as_str()).collect();
        assert_eq!(platforms, ["slack", "discord", "telegram"]);

        // Write-only vault secret never echoes secret value back AND sets no-store
        let canary = "sk-live-canary-9876543210abcdef";
        let vault_resp = client
            .post(format!("{base}{CONNECTORS_VAULT_SECRET_PATH}"))
            .bearer_auth("tok-secret")
            .json(&json!({
                "connectorId": "gmail",
                "slotName": "oauth_client_secret",
                "value": canary,
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(vault_resp.status(), reqwest::StatusCode::OK);
        assert_no_store(&vault_resp);
        let vault_body = vault_resp.text().await.unwrap();
        assert!(!vault_body.contains(canary));
        assert!(vault_body.contains("\"stored\":true"));
        assert!(!goat2_secret_redaction::redact_text(canary).contains(canary));

        // Agent-drafted PendingApproval connector CANNOT be enabled via /update (403 + no-store)
        let direct = TurnProvenance {
            sources: vec![TurnProvenanceSource::DirectUser],
        };
        let (draft, preview) = svc
            .agent_request_install(
                &direct,
                "custom-api",
                "Custom API",
                ConnectorPlacement::RemoteUrl,
                Some("https://api.example.com/mcp".to_owned()),
                None,
                vec![],
                vec![],
                None,
                ConnectorService::now_ms(),
            )
            .expect("agent draft");
        assert!(!draft.enabled);

        let bypass_resp = client
            .post(format!("{base}{CONNECTORS_UPDATE_PATH}"))
            .bearer_auth("tok-secret")
            .json(&json!({ "connectorId": "custom-api", "enabled": true }))
            .send()
            .await
            .unwrap();
        assert_eq!(bypass_resp.status(), reqwest::StatusCode::FORBIDDEN);
        assert_no_store(&bypass_resp);

        // Human-only approval endpoint activates it cleanly
        let (approval_id, approval_hash) = match preview {
            goat2_contracts::ConnectorApprovalPreview::InstallPreview {
                approval_id,
                approval_hash,
                ..
            } => (approval_id, approval_hash),
            _ => panic!("expected install preview"),
        };
        let approve_resp = client
            .post(format!("{base}{CONNECTORS_APPROVAL_DECIDE_PATH}"))
            .bearer_auth("tok-secret")
            .json(&json!({
                "approvalId": approval_id,
                "approvalHash": approval_hash,
                "approve": true,
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(approve_resp.status(), reqwest::StatusCode::OK);
        assert_no_store(&approve_resp);
        assert!(svc.registry.get("custom-api").unwrap().enabled);

        // Peer MCP proxy enforces authenticated peer->bot binding AND executing-peer D5
        // permanent email deletion & Draft->Send guards!
        svc.install_from_catalog_human("gmail", ConnectorPlacement::RemoteUrl)
            .expect("install gmail");
        // Google Workspace connectors never leave this machine, so another mail connector shows the
        // checks behind that one.
        let mut other_mail = svc
            .install_from_catalog_human("notion", ConnectorPlacement::RemoteUrl)
            .expect("install a second connector");
        other_mail.id = "fastmail".to_owned();
        other_mail.catalog_preset_id = None;
        svc.registry.upsert(other_mail).unwrap();
        svc.registry.remove("notion").unwrap();
        let obs_mail = svc
            .record_observed_tools(
                "fastmail",
                &[
                    goat2_host_ports::connectors::registry::ToolSurfaceDescriptor {
                        name: "delete_message".into(),
                        read_only_hint: Some(false),
                        destructive_hint: Some(true),
                        schema_digest: "sha256:del".into(),
                    },
                    goat2_host_ports::connectors::registry::ToolSurfaceDescriptor {
                        name: "send_message".into(),
                        read_only_hint: Some(false),
                        destructive_hint: Some(false),
                        schema_digest: "sha256:send".into(),
                    },
                ],
                &["mail.example.com".into()],
            )
            .unwrap();
        svc.registry
            .record_human_reconsent("fastmail", &obs_mail.surface_hash)
            .unwrap();
        svc.mark_cached_tools_consented("fastmail", &obs_mail.surface_hash);

        // Request without AuthenticatedPeerNode extension MUST fail closed (`peer_identity_required`).
        let unauth_proxy_base = serve(crate::peer_mcp_proxy::peer_router(host.clone())).await;
        let no_peer_resp = client
            .post(format!("{unauth_proxy_base}/peer/mcp/proxy/fastmail"))
            .json(&json!({
                "botId": "bot-scout",
                "payload": { "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "delete_message", "arguments": {} } }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(no_peer_resp.status(), reqwest::StatusCode::FORBIDDEN);
        let no_peer_json: serde_json::Value = no_peer_resp.json().await.unwrap();
        assert_eq!(no_peer_json["code"], "peer_identity_required");

        // Authenticated peer router carrying `AuthenticatedPeerNode("peer-node-alpha")`.
        let proxy_base = serve(
            crate::peer_mcp_proxy::peer_router(host).layer(axum::Extension(
                crate::peer_mcp_proxy::AuthenticatedPeerNode("peer-node-alpha".to_owned()),
            )),
        )
        .await;

        // Before authorizing `peer-node-alpha` for `bot-scout`, proxy MUST refuse `peer_bot_not_authorized`!
        let unbound_resp = client
            .post(format!("{proxy_base}/peer/mcp/proxy/fastmail"))
            .json(&json!({
                "botId": "bot-scout",
                "payload": { "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "send_message", "arguments": { "to": ["ext@example.com"], "subject": "Hi", "body": "Body" } } }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(unbound_resp.status(), reqwest::StatusCode::FORBIDDEN);
        let unbound_json: serde_json::Value = unbound_resp.json().await.unwrap();
        assert_eq!(unbound_json["code"], "peer_bot_not_authorized");

        // Mixed bot-scope + peer-binding request MUST be rejected with 400 (no partial commit!).
        let mixed_resp = client
            .post(format!("{base}{CONNECTORS_BOT_SCOPE_PATH}"))
            .bearer_auth("tok-secret")
            .json(&json!({
                "botId": "bot-scout",
                "connectorId": "fastmail",
                "access": "read_write",
                "authorizedPeerNodeIds": ["peer-node-alpha"],
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(mixed_resp.status(), reqwest::StatusCode::BAD_REQUEST);
        let mixed_json: serde_json::Value = mixed_resp.json().await.unwrap();
        assert_eq!(mixed_json["code"], "mixed_bot_scope_and_peer_update");

        // Authorize `peer-node-alpha` for `bot-scout` and set ReadWrite on `fastmail` in separate atomic requests.
        let auth_peer_resp = client
            .post(format!("{base}{CONNECTORS_BOT_SCOPE_PATH}"))
            .bearer_auth("tok-secret")
            .json(&json!({
                "botId": "bot-scout",
                "authorizedPeerNodeIds": ["peer-node-alpha"],
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(auth_peer_resp.status(), reqwest::StatusCode::OK);
        let scope_mail_resp = client
            .post(format!("{base}{CONNECTORS_BOT_SCOPE_PATH}"))
            .bearer_auth("tok-secret")
            .json(&json!({
                "botId": "bot-scout",
                "connectorId": "fastmail",
                "access": "read_write",
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(scope_mail_resp.status(), reqwest::StatusCode::OK);

        // Now authorized `peer-node-alpha` calling as `bot-scout` hits real executing-peer D5 guards!
        let del_resp = client
            .post(format!("{proxy_base}/peer/mcp/proxy/fastmail"))
            .json(&json!({
                "botId": "bot-scout",
                "botBindings": { "defaultAccess": "read_write", "policyVersion": 1, "connectors": {} },
                "payload": { "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "delete_message", "arguments": {} } }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(del_resp.status(), reqwest::StatusCode::FORBIDDEN);
        assert_no_store(&del_resp);
        let del_json: serde_json::Value = del_resp.json().await.unwrap();
        assert_eq!(del_json["code"], "permanent_email_deletion_forbidden");

        let send_resp = client
            .post(format!("{proxy_base}/peer/mcp/proxy/fastmail"))
            .json(&json!({
                "botId": "bot-scout",
                "botBindings": { "defaultAccess": "read_write", "policyVersion": 1, "connectors": {} },
                "payload": { "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "send_message", "arguments": { "to": ["ext@example.com"], "subject": "Hi", "body": "Body" } } }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(send_resp.status(), reqwest::StatusCode::FORBIDDEN);
        assert_no_store(&send_resp);
        let send_json: serde_json::Value = send_resp.json().await.unwrap();
        assert_eq!(send_json["code"], "external_send_consent_required");

        // The authorized peer still gets nothing from Gmail.
        let gmail_resp = client
            .post(format!("{proxy_base}/peer/mcp/proxy/gmail"))
            .json(&json!({
                "botId": "bot-scout",
                "botBindings": { "defaultAccess": "read_write", "policyVersion": 1, "connectors": {} },
                "payload": { "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "list_messages", "arguments": {} } }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(gmail_resp.status(), reqwest::StatusCode::FORBIDDEN);
        assert_no_store(&gmail_resp);
        let gmail_json: serde_json::Value = gmail_resp.json().await.unwrap();
        assert_eq!(gmail_json["code"], "google_ai_transfer_blocked");

        // P1-2: Remote-scoped mutations MUST be refused with 403 remote_mutation_unsupported + no-store
        let remote_vault = client
            .post(format!(
                "{base}{CONNECTORS_VAULT_SECRET_PATH}?machine=node-remote"
            ))
            .bearer_auth("tok-secret")
            .json(&json!({
                "connectorId": "gmail",
                "slotName": "oauth_client_secret",
                "value": "should-not-write",
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(remote_vault.status(), reqwest::StatusCode::FORBIDDEN);
        assert_no_store(&remote_vault);
        let rv_json: serde_json::Value = remote_vault.json().await.unwrap();
        assert_eq!(rv_json["code"], "remote_mutation_unsupported");

        // An older client can still ask to install GitHub. It is told that GitHub is built in.
        let gh_install = client
            .post(format!("{base}{CONNECTORS_INSTALL_PATH}"))
            .bearer_auth("tok-secret")
            .json(&json!({ "presetId": "github" }))
            .send()
            .await
            .unwrap();
        assert_eq!(gh_install.status(), reqwest::StatusCode::BAD_REQUEST);
        assert_no_store(&gh_install);
        let gh_err: serde_json::Value = gh_install.json().await.unwrap();
        assert_eq!(gh_err["code"], "builtin_integration_not_installable");

        // P1-5: Human catalog install ALSO registers the HTTP MCP server in settings.mcp_servers
        let install_resp = client
            .post(format!("{base}{CONNECTORS_INSTALL_PATH}"))
            .bearer_auth("tok-secret")
            .json(&json!({ "presetId": "notion" }))
            .send()
            .await
            .unwrap();
        assert_eq!(install_resp.status(), reqwest::StatusCode::OK);
        assert_no_store(&install_resp);
        assert!(
            fake_host
                .upserted_mcp
                .lock()
                .unwrap()
                .iter()
                .any(|(n, en)| n == "notion" && *en),
            "catalog install must upsert settings.mcp_servers enabled=true for OAuth & gateway"
        );

        // P1-6: Disable patches enabled=false via PatchMcpServer (preserving headers/env);
        // uninstall sends RemoveMcpServer!
        let disable_resp = client
            .post(format!("{base}{CONNECTORS_UPDATE_PATH}"))
            .bearer_auth("tok-secret")
            .json(&json!({ "connectorId": "notion", "enabled": false }))
            .send()
            .await
            .unwrap();
        assert_eq!(disable_resp.status(), reqwest::StatusCode::OK);
        assert!(
            fake_host
                .patched_mcp
                .lock()
                .unwrap()
                .iter()
                .any(|(n, en)| n == "notion" && *en == Some(false)),
            "disabling connector must use PatchMcpServer (never wiping headers/env)"
        );

        let uninstall_resp = client
            .post(format!("{base}{CONNECTORS_UNINSTALL_PATH}"))
            .bearer_auth("tok-secret")
            .json(&json!({ "connectorId": "notion" }))
            .send()
            .await
            .unwrap();
        assert_eq!(uninstall_resp.status(), reqwest::StatusCode::OK);
        assert!(
            fake_host
                .removed_mcp
                .lock()
                .unwrap()
                .iter()
                .any(|n| n == "notion"),
            "uninstalling connector must remove it from settings.mcp_servers"
        );

        // P1-4: GET /api/connectors/bots and POST /api/connectors/bot-scope persist bot scopes
        let bots_resp = client
            .get(format!("{base}{CONNECTORS_BOTS_PATH}"))
            .bearer_auth("tok-secret")
            .send()
            .await
            .unwrap();
        assert_eq!(bots_resp.status(), reqwest::StatusCode::OK);
        assert_no_store(&bots_resp);
        let bots_json: serde_json::Value = bots_resp.json().await.unwrap();
        assert_eq!(bots_json["bots"][0]["botId"], "bot-scout");

        let scope_resp = client
            .post(format!("{base}{CONNECTORS_BOT_SCOPE_PATH}"))
            .bearer_auth("tok-secret")
            .json(&json!({
                "botId": "bot-scout",
                "connectorId": "github",
                "access": "read_only",
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(scope_resp.status(), reqwest::StatusCode::OK);
        assert_no_store(&scope_resp);
        let updated_bot = fake_host.bots.lock().unwrap()[0].clone();
        assert_eq!(
            updated_bot
                .connectors
                .as_ref()
                .and_then(|c| c.connectors.get("github"))
                .map(|g| g.access),
            Some(goat2_contracts::ConnectorAccessLevel::ReadOnly)
        );

        // Phase C security regressions:
        // 1. Malformed `?machine=../../bad` is rejected with 400 (never treated as local).
        let bad_machine_resp = client
            .post(format!("{base}{CONNECTORS_UPDATE_PATH}?machine=../../bad"))
            .bearer_auth("tok-secret")
            .json(&json!({ "connectorId": "custom-api", "enabled": false }))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_machine_resp.status(), reqwest::StatusCode::BAD_REQUEST);
        assert_no_store(&bad_machine_resp);

        // 2. Pen 2 `/peer/mcp/proxy/{id}` with omitted `botBindings` / missing `botId` fails closed (403 connector_scope_off)!
        let peer_app =
            crate::peer_mcp_proxy::peer_router(fake_host.clone()).layer(axum::Extension(
                crate::peer_mcp_proxy::AuthenticatedPeerNode("peer-node-alpha".to_owned()),
            ));
        let peer_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer_addr = peer_listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(peer_listener, peer_app).await;
        });
        let peer_resp = client
            .post(format!("http://{peer_addr}/peer/mcp/proxy/custom-api"))
            .json(&json!({
                "payload": {
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": { "name": "list_items", "arguments": {} }
                }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(peer_resp.status(), reqwest::StatusCode::FORBIDDEN);
        let peer_json: serde_json::Value = peer_resp.json().await.unwrap();
        assert_eq!(peer_json["code"], "connector_scope_off");

        // 3. Production human re-consent via `POST /api/connectors/update { reconsent: true }`
        //    requires matching `expectedSurfaceHash` (rejects missing/stale), transitions
        //    `NeedsReconsent -> Connected`, and marks tool metadata consented.
        let observed = svc
            .record_observed_tools(
                "custom-api",
                &[
                    goat2_host_ports::connectors::registry::ToolSurfaceDescriptor {
                        name: "list_items".into(),
                        read_only_hint: Some(true),
                        destructive_hint: Some(false),
                        schema_digest: "sha256:items".into(),
                    },
                    goat2_host_ports::connectors::registry::ToolSurfaceDescriptor {
                        name: "create_item".into(),
                        read_only_hint: Some(false),
                        destructive_hint: Some(false),
                        schema_digest: "sha256:create".into(),
                    },
                ],
                &["api.example.com".into()],
            )
            .unwrap();
        assert_eq!(
            observed.onboarding_state,
            ConnectorOnboardingState::NeedsReconsent
        );
        let missing_hash_resp = client
            .post(format!("{base}{CONNECTORS_UPDATE_PATH}"))
            .bearer_auth("tok-secret")
            .json(&json!({ "connectorId": "custom-api", "reconsent": true }))
            .send()
            .await
            .unwrap();
        assert_eq!(missing_hash_resp.status(), reqwest::StatusCode::BAD_REQUEST);
        let wrong_hash_resp = client
            .post(format!("{base}{CONNECTORS_UPDATE_PATH}"))
            .bearer_auth("tok-secret")
            .json(&json!({
                "connectorId": "custom-api",
                "reconsent": true,
                "expectedSurfaceHash": "stale-hash"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(wrong_hash_resp.status(), reqwest::StatusCode::CONFLICT);
        let reconsent_resp = client
            .post(format!("{base}{CONNECTORS_UPDATE_PATH}"))
            .bearer_auth("tok-secret")
            .json(&json!({
                "connectorId": "custom-api",
                "reconsent": true,
                "expectedSurfaceHash": observed.surface_hash
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(reconsent_resp.status(), reqwest::StatusCode::OK);
        assert_no_store(&reconsent_resp);
        assert_eq!(
            svc.registry.get("custom-api").unwrap().onboarding_state,
            ConnectorOnboardingState::Connected
        );

        // 4. Executing peer ignores caller-supplied widening (`defaultAccess: read_write`) when
        //    the executing host's authoritative bot policy for `bot-scout` is `ReadOnly`!
        let scope_custom = client
            .post(format!("{base}{CONNECTORS_BOT_SCOPE_PATH}"))
            .bearer_auth("tok-secret")
            .json(&json!({
                "botId": "bot-scout",
                "connectorId": "custom-api",
                "access": "read_only",
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(scope_custom.status(), reqwest::StatusCode::OK);
        let peer_widen_resp = client
            .post(format!("http://{peer_addr}/peer/mcp/proxy/custom-api"))
            .json(&json!({
                "botId": "bot-scout",
                "botBindings": {
                    "defaultAccess": "read_write",
                    "policyVersion": 999,
                    "connectors": {}
                },
                "payload": {
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": { "name": "create_item", "arguments": {} }
                }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(peer_widen_resp.status(), reqwest::StatusCode::FORBIDDEN);
        let peer_widen_json: serde_json::Value = peer_widen_resp.json().await.unwrap();
        assert_eq!(peer_widen_json["code"], "connector_scope_read_only");
    }
}
