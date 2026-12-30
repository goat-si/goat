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
use axum::response::Response;
use axum::routing::{get, post};
use goat2_contracts::{
    CONNECTORS_APPROVAL_DECIDE_PATH, CONNECTORS_INSTALL_PATH, CONNECTORS_OAUTH_COMPLETE_PATH,
    CONNECTORS_OAUTH_LOGIN_PATH, CONNECTORS_OAUTH_REVOKE_PATH, CONNECTORS_RESTART_PATH,
    CONNECTORS_SNAPSHOT_PATH, CONNECTORS_STANDING_GRANT_REVOKE_PATH, CONNECTORS_UNINSTALL_PATH,
    CONNECTORS_UPDATE_PATH, CONNECTORS_VAULT_SECRET_PATH,
};
use goat2_host_ports::connectors::ConnectorService;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::account_http::json_response;
use crate::api::WsHost;
use crate::http_common::{
    ErrorEnvelope, HttpAnswer, HttpSurfaceGuard, Refused, check_bearer_auth as check_auth,
    error_json, finish_no_store as finish, ok_json, preflight, read_bounded_json,
};
use crate::http_guard::HttpGuard;
use crate::peer_http_proxy::{PeerHttpRequest, proxy_peer_http, valid_machine_id};

mod handlers;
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

use handlers::{
    post_decide_approval, post_default_write_tier, post_install, post_restart,
    post_revoke_bot_read_only_allow, post_revoke_grant, post_tool_tier, post_uninstall,
    post_update, post_vault_secret,
};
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

impl HttpSurfaceGuard for ConnectorsHttpState {
    const ENVELOPE: ErrorEnvelope = ErrorEnvelope::Flat;
    fn http_guard(&self) -> Option<&HttpGuard> {
        self.http_guard.as_ref()
    }
    fn ui_token(&self) -> Option<&str> {
        self.ui_token.as_deref()
    }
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
    preflight(&s, &headers, "GET, OPTIONS", "Authorization")
}

async fn preflight_post(State(s): State<ConnectorsHttpState>, headers: HeaderMap) -> Response {
    preflight(&s, &headers, "POST, OPTIONS", "Authorization, Content-Type")
}

async fn read_json<T: serde::de::DeserializeOwned>(
    s: &ConnectorsHttpState,
    headers: &HeaderMap,
    body: Body,
) -> Result<T, Response> {
    read_bounded_json(s, headers, body, MAX_BODY_BYTES, |_| {
        let message = "Invalid JSON request body.";
        error_json(s, headers, StatusCode::BAD_REQUEST, "invalid_json", message)
    })
    .await
    .map_err(|refused| *refused)
}

/// What a change goes through before its handler acts: the caller, then this machine, then the body.
async fn admit<T: serde::de::DeserializeOwned>(
    s: &ConnectorsHttpState,
    headers: &HeaderMap,
    query: Option<&str>,
    body: Body,
) -> Result<T, Refused> {
    check_auth(s, headers)?;
    reject_remote_mutation(s, headers, query)?;
    Ok(read_json(s, headers, body).await?)
}

fn service_or_503(
    s: &ConnectorsHttpState,
    headers: &HeaderMap,
) -> Result<Arc<ConnectorService>, Box<Response>> {
    s.host.connectors_service().ok_or_else(|| {
        Box::new(error_json(
            s,
            headers,
            StatusCode::SERVICE_UNAVAILABLE,
            "connectors_unavailable",
            "Connector service unavailable.",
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
            return Err(Box::new(error_json(
                s,
                headers,
                StatusCode::BAD_REQUEST,
                "invalid_machine_id",
                "Invalid machine identifier.",
            )));
        }
        let is_local = s
            .host
            .this_machine()
            .is_some_and(|m| m.node_id == raw_machine);
        if !is_local {
            return Err(Box::new(error_json(
                s,
                headers,
                StatusCode::FORBIDDEN,
                "remote_mutation_unsupported",
                "Connector mutations apply only to the local host; switch scope to This machine or manage connectors on that host directly.",
            )));
        }
    }
    Ok(())
}

/// For another host. It asks on its own behalf, so no client capability comes with it.
async fn get_local_snapshot_only(
    State(s): State<ConnectorsHttpState>,
    headers: HeaderMap,
) -> HttpAnswer {
    local_snapshot(s, headers, None).await
}

async fn local_snapshot(
    s: ConnectorsHttpState,
    headers: HeaderMap,
    query: Option<&str>,
) -> HttpAnswer {
    let svc = service_or_503(&s, &headers)?;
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
    Ok(ok_json(&s, &headers, json!(snap)))
}

async fn get_bots(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> HttpAnswer {
    check_auth(&s, &headers)?;
    reject_remote_mutation(&s, &headers, query.as_deref())?;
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
    Ok(ok_json(&s, &headers, json!({ "bots": bots })))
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
) -> HttpAnswer {
    let req: BotScopeUpdateRequest = admit(&s, &headers, query.as_deref(), body).await?;
    let has_scope_fields =
        req.connectors.is_some() || req.connector_id.is_some() || req.access.is_some();
    if req.authorized_peer_node_ids.is_some() && has_scope_fields {
        return Ok(error_json(
            &s,
            &headers,
            StatusCode::BAD_REQUEST,
            "mixed_bot_scope_and_peer_update",
            "Update bot connector scope and authorizedPeerNodeIds in separate requests.",
        ));
    }
    if let Some(peers) = req.authorized_peer_node_ids.as_ref() {
        if let Err(err) =
            goat2_host_ports::connectors::peer_proxy::PeerMcpProxyPool::validate_peer_node_ids(
                peers,
            )
        {
            return Ok(error_json(
                &s,
                &headers,
                StatusCode::BAD_REQUEST,
                "invalid_peer_binding",
                &err,
            ));
        }
        if !s
            .host
            .bots()
            .into_iter()
            .any(|b| b.bot_id.as_str() == req.bot_id)
        {
            return Ok(error_json(
                &s,
                &headers,
                StatusCode::NOT_FOUND,
                "bot_not_found",
                "Bot not found.",
            ));
        }
        let svc = service_or_503(&s, &headers)?;
        if let Err(err) = svc.proxy_pool.set_bot_authorized_peers(&req.bot_id, peers) {
            return Ok(error_json(
                &s,
                &headers,
                StatusCode::INTERNAL_SERVER_ERROR,
                "peer_binding_persist_failed",
                &err,
            ));
        }
        return Ok(ok_json(&s, &headers, json!({ "ok": true })));
    }
    let merged_bindings =
        if let Some(explicit) = req.connectors {
            explicit
        } else if let (Some(connector_id), Some(access)) = (req.connector_id, req.access) {
            let Some(bot) = s
                .host
                .bots()
                .into_iter()
                .find(|b| b.bot_id.as_str() == req.bot_id)
            else {
                return Ok(error_json(
                    &s,
                    &headers,
                    StatusCode::NOT_FOUND,
                    "bot_not_found",
                    "Bot not found.",
                ));
            };
            let mut bindings = bot
                .connectors
                .unwrap_or(goat2_contracts::BotConnectorBindings {
                    default_access: goat2_contracts::ConnectorAccessLevel::ReadWrite,
                    policy_version: 0,
                    connectors: std::collections::BTreeMap::new(),
                });
            bindings.policy_version = bindings.policy_version.saturating_add(1);
            let entry = bindings.connectors.entry(connector_id).or_insert(
                goat2_contracts::BotConnectorGrant {
                    access,
                    allowed_accounts: None,
                    allowed_tools: None,
                    approval_override: None,
                },
            );
            entry.access = access;
            bindings
        } else {
            return Ok(error_json(
                &s,
                &headers,
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "Provide connectors, connectorId + access, or authorizedPeerNodeIds.",
            ));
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
    Ok(match s.host.command(frame).await {
        Ok(val) => ok_json(&s, &headers, json!({ "ok": true, "bot": val.bot })),
        Err(err) => error_json(
            &s,
            &headers,
            StatusCode::BAD_REQUEST,
            &err.reason,
            &err.message,
        ),
    })
}

async fn get_snapshot(
    State(s): State<ConnectorsHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> HttpAnswer {
    check_auth(&s, &headers)?;
    if let Some(machine) = machine_param(query.as_deref()) {
        let is_local = s.host.this_machine().is_some_and(|m| m.node_id == machine);
        if !is_local {
            // Phone router enforces single-hop: only desktop/web local-UI forwards `?machine=`.
            if s.ui_token.is_none() {
                return Ok(error_json(
                    &s,
                    &headers,
                    StatusCode::FORBIDDEN,
                    "phone_single_hop_only",
                    "Mobile clients query their paired host directly.",
                ));
            }
            return Ok(
                match proxy_peer_http(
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
                    Err(_) => error_json(
                        &s,
                        &headers,
                        StatusCode::SERVICE_UNAVAILABLE,
                        "remote_unavailable",
                        "Remote machine unreachable.",
                    ),
                },
            );
        }
    }
    local_snapshot(s, headers, query.as_deref()).await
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

#[cfg(test)]
#[path = "connectors_http_tests.rs"]
mod tests;
