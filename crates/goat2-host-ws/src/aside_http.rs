//! Local-UI and Pen 2 remote HTTP routes for Aside Settings diagnostics, read-only CLI discovery,
//! and Remote Control folder grant management (`/api/providers/aside/*`).
//!
//! Security & Architecture Invariants:
//! - Mounted inside `goat2_host_ws::auth_routing_router` (+0 lines in `crates/goat2-host/src/`
//!   and +0 lines in `crates/goat2-host-core/src/`) and in `ws::peer` behind
//!   `PeerCapability::ManageSettings` so remote machines run discovery/revocation locally without
//!   ever transmitting `apiToken` across Pen 2.
//! - Constant-time Bearer `ui_token` verification runs BEFORE reading any request body.
//! - Every response carries `Cache-Control: no-store`, `Pragma: no-cache`,
//!   `X-Content-Type-Options: nosniff`, and Origin-matched CORS headers.
//! - Never returns `apiToken`, raw emails, userIds, or unredacted profile paths.

use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use goat2_aside_acp::config::{AsideAcpConfig, DEFAULT_ASIDE_API_URL};
use goat2_aside_acp::errors::AsideError;
use goat2_aside_acp::ext::{self, RevokeAppGrantRequest, RevokeFolderGrantRequest};
use goat2_aside_acp::goat_tools::{self, Account};
use goat2_host_engines::providers::aside_config::{
    AsideConfigError, ResolvedAsideInstance, aside_instance_ids, resolve_aside_instance,
};
use goat2_host_kit::auth::{ClientTokenStore, ClientTokenSummary};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::account_http::json_response;
use crate::api::WsHost;
use crate::http_common::{
    ErrorEnvelope, HttpAnswer, HttpSurfaceGuard, Outdated, PeerBody, PeerPolicy, Refused,
    check_bearer_auth, error_json, finish_no_store, preflight, read_bounded, relay_peer_json,
};
use crate::http_guard::HttpGuard;
use crate::peer_http_proxy::{PeerHttpRequest, extract_remote_machine};

const MAX_BODY_BYTES: usize = 16 * 1024;
const MAX_RESPONSE_BYTES: usize = 256 * 1024;
const PEER_PROXY_TIMEOUT: Duration = Duration::from_secs(20);
const LOCAL_REVOKE_BUDGET: Duration = Duration::from_secs(15);

const PATH_DIAGNOSTICS: &str = "/api/providers/aside/diagnostics";
const PATH_GOAT_TOOLS: &str = "/api/providers/aside/goat-tools";
/// Only for the window of this computer, never for another machine.
const PATH_GOAT_TOOLS_KEY: &str = "/api/providers/aside/goat-tools/key";
const PATH_SHOW_ASIDE: &str = "/api/providers/aside/goat-tools/show-aside";
const PATH_REVOKE_GRANT: &str = "/api/providers/aside/folder-grants/revoke";
const PATH_REVOKE_APP_GRANT: &str = "/api/providers/aside/app-grants/revoke";

static REVOKE_LOCK: LazyLock<tokio::sync::Mutex<()>> =
    LazyLock::new(|| tokio::sync::Mutex::new(()));

#[derive(Clone)]
struct AsideHttpState {
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    ui_token: Option<String>,
    http_guard: Option<HttpGuard>,
    is_peer: bool,
}

impl HttpSurfaceGuard for AsideHttpState {
    const ENVELOPE: ErrorEnvelope = ErrorEnvelope::Nested;
    fn http_guard(&self) -> Option<&HttpGuard> {
        self.http_guard.as_ref()
    }
    fn ui_token(&self) -> Option<&str> {
        self.ui_token.as_deref()
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RevokeBody {
    #[serde(default)]
    instance_id: Option<String>,
    #[serde(default)]
    path: String,
    #[serde(default)]
    grant_id: Option<String>,
    #[serde(default)]
    agent_id: Option<String>,
    #[serde(default)]
    host_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RevokeAppBody {
    #[serde(default)]
    instance_id: Option<String>,
    grant_id: String,
    #[serde(default)]
    agent_id: Option<String>,
    #[serde(default)]
    host_id: Option<String>,
}

/// Local-UI router mounted inside `auth_routing_router`.
pub fn router(
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    ui_token: String,
    http_guard: HttpGuard,
) -> Router {
    build_router(AsideHttpState {
        host,
        data_dir,
        ui_token: Some(ui_token),
        http_guard: Some(http_guard),
        is_peer: false,
    })
}

/// Peer router mounted in `ws::peer` behind `PeerCapability::ManageSettings`.
pub fn peer_router(host: Arc<dyn WsHost>, data_dir: PathBuf) -> Router {
    build_router(AsideHttpState {
        host,
        data_dir,
        ui_token: None,
        http_guard: None,
        is_peer: true,
    })
}

fn build_router(state: AsideHttpState) -> Router {
    let own = Router::new()
        .route(
            PATH_GOAT_TOOLS_KEY,
            post(post_goat_tools_key)
                .delete(delete_goat_tools_key)
                .options(preflight_key),
        )
        .route(
            PATH_SHOW_ASIDE,
            post(post_show_aside).options(preflight_post),
        );
    let own = if state.is_peer { Router::new() } else { own };
    own.route(
        PATH_DIAGNOSTICS,
        get(get_diagnostics).options(preflight_get),
    )
    .route(PATH_GOAT_TOOLS, get(get_goat_tools).options(preflight_get))
    .route(
        PATH_REVOKE_GRANT,
        post(post_revoke_grant).options(preflight_post),
    )
    .route(
        PATH_REVOKE_APP_GRANT,
        post(post_revoke_app_grant).options(preflight_post),
    )
    .with_state(state)
}

async fn preflight_get(State(state): State<AsideHttpState>, headers: HeaderMap) -> Response {
    preflight(
        &state,
        &headers,
        "GET, OPTIONS",
        "Authorization, Content-Type",
    )
}

async fn preflight_post(State(state): State<AsideHttpState>, headers: HeaderMap) -> Response {
    preflight(
        &state,
        &headers,
        "POST, OPTIONS",
        "Authorization, Content-Type",
    )
}

async fn preflight_key(State(state): State<AsideHttpState>, headers: HeaderMap) -> Response {
    let methods = "POST, DELETE, OPTIONS";
    preflight(&state, &headers, methods, "Authorization, Content-Type")
}

const PEER_POLICY: PeerPolicy<'static> = PeerPolicy {
    forbidden: Some("This machine does not have permission to manage Aside settings on that host."),
    outdated: Outdated::MissingRouteWithoutCode,
    outdated_message: "Update GOAT 2 on that machine to inspect Aside diagnostics and folder grants.",
    body: PeerBody::AsSent,
};

/// The answer of the machine the query names, or None when that is this one. A peer never asks a second machine.
async fn relayed(
    state: &AsideHttpState,
    headers: &HeaderMap,
    raw_query: Option<&str>,
    request: PeerHttpRequest<'_>,
) -> Result<Option<Response>, Box<Response>> {
    if state.is_peer {
        return Ok(None);
    }
    let remote = extract_remote_machine(&*state.host, raw_query).map_err(|message| {
        let status = StatusCode::BAD_REQUEST;
        Box::new(error_json(
            state,
            headers,
            status,
            "invalid_machine",
            message,
        ))
    })?;
    let Some((machine_id, rest_query)) = remote else {
        return Ok(None);
    };
    let target = match rest_query.as_str() {
        "" => request.path_and_query.to_owned(),
        rest => format!("{}?{rest}", request.path_and_query),
    };
    let request = PeerHttpRequest {
        path_and_query: &target,
        ..request
    };
    let answer = relay_peer_json(
        state,
        headers,
        &*state.host,
        &machine_id,
        request,
        &PEER_POLICY,
    );
    Ok(Some(answer.await))
}

fn query_instance_id(raw_query: Option<&str>) -> String {
    url::form_urlencoded::parse(raw_query.unwrap_or_default().as_bytes())
        .find_map(|(k, v)| (k == "instanceId").then(|| v.trim().to_owned()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "aside".to_owned())
}

fn to_aside_config(resolved: &ResolvedAsideInstance) -> AsideAcpConfig {
    let mut cfg = AsideAcpConfig::from_env();
    // Strictly isolate runtime credentials and overrides to the selected GOAT provider instance
    // so clearing a field in Settings never silently inherits an unrelated shell token/selector.
    cfg.api_token = resolved.api_token().map(str::to_owned);
    cfg.api_url = resolved
        .api_url
        .as_deref()
        .unwrap_or(DEFAULT_ASIDE_API_URL)
        .trim_end_matches('/')
        .to_owned();
    cfg.account = resolved.aside_account.clone();
    cfg.profile = resolved.aside_profile.clone();
    cfg.host = resolved.aside_host.clone();
    if let Some(ref bin) = resolved.aside_bin {
        cfg.aside_bin = bin.clone();
    }
    if let Some(ref home) = resolved.aside_home {
        cfg.aside_home = Some(home.clone());
    }
    cfg
}

fn map_config_err(err: AsideConfigError) -> (StatusCode, &'static str, String) {
    match err {
        AsideConfigError::InvalidInstanceId => (
            StatusCode::BAD_REQUEST,
            "invalid_instance_id",
            err.to_string(),
        ),
        AsideConfigError::NotFound => (StatusCode::NOT_FOUND, "not_found", err.to_string()),
        AsideConfigError::WrongDriver => (StatusCode::BAD_REQUEST, "wrong_driver", err.to_string()),
        AsideConfigError::Unreadable(msg) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "config_unreadable",
            msg.to_owned(),
        ),
    }
}

fn map_aside_err(err: &AsideError) -> (StatusCode, &'static str) {
    match err {
        AsideError::InvalidSelection { .. } => (StatusCode::BAD_REQUEST, "invalid_request"),
        AsideError::Auth { .. }
        | AsideError::SignedOut { .. }
        | AsideError::AccountSignedOut { .. } => (StatusCode::UNAUTHORIZED, "aside_unauthorized"),
        AsideError::RateLimit { .. } => (StatusCode::TOO_MANY_REQUESTS, "rate_limited"),
        AsideError::RemoteUnavailable { code, .. } => match code.as_str() {
            "NO_API_TOKEN" => (StatusCode::BAD_REQUEST, "no_api_token"),
            "UNAUTHORIZED" => (StatusCode::UNAUTHORIZED, "aside_unauthorized"),
            "HOST_OFFLINE" | "NO_ONLINE_HOST" => (StatusCode::SERVICE_UNAVAILABLE, "host_offline"),
            _ => (StatusCode::BAD_GATEWAY, "remote_unavailable"),
        },
        AsideError::Offline { .. } | AsideError::BrowserClosed { .. } => {
            (StatusCode::SERVICE_UNAVAILABLE, "aside_offline")
        }
        AsideError::Cancelled { .. }
        | AsideError::CliOutdated { .. }
        | AsideError::Internal { .. } => (StatusCode::BAD_GATEWAY, "aside_error"),
    }
}

/// The settings of the Aside account a GET names, or the answer when another machine or an error gives it.
async fn aside_config(
    state: &AsideHttpState,
    headers: &HeaderMap,
    raw_query: Option<&str>,
    path: &'static str,
) -> Result<(String, AsideAcpConfig), Refused> {
    check_bearer_auth(state, headers)?;
    let request = PeerHttpRequest {
        method: "GET",
        path_and_query: path,
        content_type: None,
        body: &[],
        max_response_bytes: MAX_RESPONSE_BYTES,
        timeout: PEER_PROXY_TIMEOUT,
    };
    if let Some(answer) = relayed(state, headers, raw_query, request).await? {
        return Err(answer.into());
    }

    let instance_id = query_instance_id(raw_query);
    let resolved = match resolve_aside_instance(&state.data_dir, &instance_id) {
        Ok(r) => r,
        Err(err) => {
            let (status, code, msg) = map_config_err(err);
            return Err(error_json(state, headers, status, code, &msg).into());
        }
    };
    let mut cfg = to_aside_config(&resolved);
    cfg.goat_mcp_url = state.host.mcp_url();
    Ok((instance_id, cfg))
}

async fn get_diagnostics(
    State(state): State<AsideHttpState>,
    RawQuery(raw_query): RawQuery,
    headers: HeaderMap,
) -> HttpAnswer {
    let named = aside_config(&state, &headers, raw_query.as_deref(), PATH_DIAGNOSTICS).await;
    let (instance_id, cfg) = named?;
    let report = ext::collect_diagnostics(&cfg).await;
    Ok(finish_no_store(
        &state,
        &headers,
        json_response(
            StatusCode::OK,
            json!({ "instanceId": instance_id, "diagnostics": report }),
        ),
    ))
}

/// The keys the page of this provider lists: those of its account, and those of an account that no other provider has, so
/// that every key can be revoked somewhere.
async fn page_keys(
    state: &AsideHttpState,
    instance_id: &str,
    account: Option<&str>,
    mut keys: Vec<ClientTokenSummary>,
) -> Vec<ClientTokenSummary> {
    if (keys.iter()).all(|key| key.account.is_none() || key.account.as_deref() == account) {
        return keys;
    }
    let others = aside_instance_ids(&state.data_dir).unwrap_or_default();
    // All at once, as each can take as long as a CLI that hangs.
    let others = others.iter().filter(|other| *other != instance_id);
    let others = futures_util::future::join_all(others.map(async |other| {
        let resolved = resolve_aside_instance(&state.data_dir, other).ok()?;
        let cfg = to_aside_config(&resolved);
        match cfg.active_token() {
            Some(_) => key_account(&cfg, other).await.map(|account| account.id),
            None => goat_tools::account_id(&cfg).await,
        }
    }));
    let others = others.await;
    keys.retain(|key| {
        let of = |id: &str| key.account.as_deref() == Some(id);
        account.is_some_and(of) || !others.iter().flatten().any(|other| of(other))
    });
    keys
}

/// The account a key is made for. An API token names its own account and nobody tells GOAT which, so the provider itself
/// stands for it.
async fn key_account(cfg: &AsideAcpConfig, instance_id: &str) -> Option<Account> {
    if cfg.active_token().is_none() {
        return goat_tools::account(cfg).await;
    }
    Some(Account {
        id: format!("provider:{instance_id}"),
        name: None,
    })
}

/// What a look found, together with what GOAT knows about the keys of the account.
fn tools_state(found: Value, account: Option<&str>, tokens: Option<&ClientTokenStore>) -> Value {
    // Without the account nobody can tell whether its key still counts.
    if account.is_none() {
        return Value::Null;
    }
    // Aside keeps its last list of tools, so its entry alone does not show this.
    if matches!(found.as_str(), Some("connected" | "no_tools"))
        && tokens.is_some_and(|tokens| tokens.is_aside_key_refused(account))
    {
        return json!("key_refused");
    }
    if found == "connected" && tokens.is_some_and(|tokens| tokens.is_aside_key_ending(account)) {
        return json!("key_ends_soon");
    }
    // A sign-in proves more than a look that found no entry, such as one with another name for this computer.
    if matches!(found.as_str(), Some("missing" | "other_goat"))
        && tokens.is_some_and(|tokens| tokens.is_aside_key_in_use(account))
    {
        return json!("key_used");
    }
    found
}

async fn get_goat_tools(
    State(state): State<AsideHttpState>,
    RawQuery(raw_query): RawQuery,
    headers: HeaderMap,
) -> HttpAnswer {
    let named = aside_config(&state, &headers, raw_query.as_deref(), PATH_GOAT_TOOLS).await;
    let (instance_id, cfg) = named?;
    let (found, account) = tokio::join!(goat_tools::check(&cfg), key_account(&cfg, &instance_id));
    let account_id = account.as_ref().map(|account| account.id.as_str());
    let found = match goat_tools::has_wrong_account(&cfg) {
        true => json!("wrong_account"),
        false => tools_state(json!(found), account_id, state.host.client_tokens()),
    };
    // Only the window of this computer can end one.
    let keys = match state.host.client_tokens().filter(|_| !state.is_peer) {
        Some(tokens) => page_keys(&state, &instance_id, account_id, tokens.aside_keys()).await,
        None => Vec::new(),
    };
    let keys = keys.into_iter().map(|key| {
        let is_own = account_id.is_some() && key.account.as_deref() == account_id;
        json!({ "id": key.id, "account": key.account, "isOwn": is_own, "createdAt": key.created_at, "expiresAt": key.expires_at, "lastUsedAt": key.last_used_at })
    });
    let body = json!({
        "instanceId": instance_id,
        "state": found,
        "address": cfg.goat_mcp_url,
        "canShow": goat_tools::CAN_SHOW_APP,
        "keys": keys.collect::<Vec<_>>(),
        "account": account.and_then(|account| account.name),
    });
    Ok(finish_no_store(
        &state,
        &headers,
        json_response(StatusCode::OK, body),
    ))
}

/// The settings for a step that only this computer's own window may take.
async fn own_config(
    state: &AsideHttpState,
    headers: &HeaderMap,
    raw_query: Option<&str>,
) -> Result<AsideAcpConfig, Refused> {
    check_bearer_auth(state, headers)?;
    let refuse = |why| {
        let status = StatusCode::FORBIDDEN;
        Refused::from(error_json(state, headers, status, "not_this_computer", why))
    };
    let elsewhere = "Connect GOAT's tools on the computer where this GOAT and Aside run.";
    if !matches!(extract_remote_machine(&*state.host, raw_query), Ok(None)) {
        return Err(refuse(elsewhere));
    }
    let (_, cfg) = aside_config(state, headers, raw_query, PATH_GOAT_TOOLS).await?;
    match goat_tools::app_open(&cfg).await {
        None => Err(refuse(elsewhere)),
        Some(Ok(())) => Ok(cfg),
        Some(Err(error)) => {
            let (status, code) = map_aside_err(&error);
            Err(error_json(state, headers, status, code, &error.to_string()).into())
        }
    }
}

/// Makes the key for Aside's entry. It is in this one answer and nowhere else.
async fn post_goat_tools_key(
    State(state): State<AsideHttpState>,
    RawQuery(raw_query): RawQuery,
    headers: HeaderMap,
) -> HttpAnswer {
    let cfg = own_config(&state, &headers, raw_query.as_deref()).await?;
    let account = key_account(&cfg, &query_instance_id(raw_query.as_deref())).await;
    // A key that belongs to no account would never end with the others of its account.
    let made = (state.host.client_tokens().zip(account.as_ref()))
        .map(|(tokens, account)| tokens.create_aside_key(Some(&account.id)));
    let Some(Ok(made)) = made else {
        let (status, why) = (
            StatusCode::INTERNAL_SERVER_ERROR,
            "GOAT could not save a key for Aside.",
        );
        return Ok(error_json(&state, &headers, status, "key_not_made", why));
    };
    let body = json!({ "id": made.summary.id, "key": made.token, "address": cfg.goat_mcp_url, "account": account.map(|account| account.name) });
    Ok(finish_no_store(
        &state,
        &headers,
        json_response(StatusCode::OK, body),
    ))
}

/// Ends a key of Aside that nobody used yet, and one in use only when the person asked for that. No other key can be named.
async fn delete_goat_tools_key(
    State(state): State<AsideHttpState>,
    RawQuery(raw_query): RawQuery,
    headers: HeaderMap,
) -> HttpAnswer {
    check_bearer_auth(&state, &headers)?;
    let query = raw_query.unwrap_or_default();
    let id = url::form_urlencoded::parse(query.as_bytes()).find(|(name, _)| name == "id");
    let (mut is_ended, mut is_used) = (false, false);
    if let (Some(tokens), Some((_, id))) = (state.host.client_tokens(), id) {
        let is_aside = || tokens.aside_keys().iter().any(|key| key.id == id);
        let even_used = query.split('&').any(|part| part == "evenUsed=true");
        is_ended = if even_used {
            is_aside() && tokens.revoke(&id).unwrap_or(false)
        } else {
            tokens.cancel_aside_key(&id).unwrap_or(false)
        };
        is_used = !is_ended && is_aside();
    }
    let body = json!({ "revoked": is_ended, "used": is_used });
    Ok(finish_no_store(
        &state,
        &headers,
        json_response(StatusCode::OK, body),
    ))
}

async fn post_show_aside(
    State(state): State<AsideHttpState>,
    RawQuery(raw_query): RawQuery,
    headers: HeaderMap,
) -> HttpAnswer {
    let _open = own_config(&state, &headers, raw_query.as_deref()).await?;
    let body = json!({ "shown": goat_tools::show_app().await });
    Ok(finish_no_store(
        &state,
        &headers,
        json_response(StatusCode::OK, body),
    ))
}

async fn post_revoke_grant(
    State(state): State<AsideHttpState>,
    RawQuery(raw_query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> HttpAnswer {
    check_bearer_auth(&state, &headers)?;
    let bytes = read_bounded(&state, &headers, body, MAX_BODY_BYTES).await?;

    let request = PeerHttpRequest {
        method: "POST",
        path_and_query: PATH_REVOKE_GRANT,
        content_type: Some("application/json"),
        body: &bytes,
        max_response_bytes: MAX_RESPONSE_BYTES,
        timeout: PEER_PROXY_TIMEOUT,
    };
    if let Some(answer) = relayed(&state, &headers, raw_query.as_deref(), request).await? {
        return Ok(answer);
    }

    let req: RevokeBody = match serde_json::from_slice(&bytes) {
        Ok(parsed) => parsed,
        Err(_) => {
            return Ok(error_json(
                &state,
                &headers,
                StatusCode::BAD_REQUEST,
                "invalid_json",
                "Invalid JSON body for folder grant revocation.",
            ));
        }
    };

    let instance_id = req
        .instance_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("aside")
        .to_owned();

    let resolved = match resolve_aside_instance(&state.data_dir, &instance_id) {
        Ok(r) => r,
        Err(err) => {
            let (status, code, msg) = map_config_err(err);
            return Ok(error_json(&state, &headers, status, code, &msg));
        }
    };
    let cfg = to_aside_config(&resolved);

    let revoke_req = RevokeFolderGrantRequest {
        path: req.path,
        grant_id: req.grant_id,
        agent_id: req.agent_id,
        host_id: req.host_id,
    };
    let outcome = tokio::time::timeout(LOCAL_REVOKE_BUDGET, async {
        let _guard = REVOKE_LOCK.lock().await;
        ext::revoke_folder_grant(&cfg, &revoke_req).await
    })
    .await;
    Ok(match outcome {
        Ok(Ok(res)) => finish_no_store(&state, &headers, json_response(StatusCode::OK, json!(res))),
        Ok(Err(err)) => {
            let (status, code) = map_aside_err(&err);
            error_json(
                &state,
                &headers,
                status,
                code,
                &cfg.without_token(&err.to_string()),
            )
        }
        Err(_) => error_json(
            &state,
            &headers,
            StatusCode::GATEWAY_TIMEOUT,
            "revoke_timeout",
            "Folder grant revocation timed out before completing.",
        ),
    })
}

async fn post_revoke_app_grant(
    State(state): State<AsideHttpState>,
    RawQuery(raw_query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> HttpAnswer {
    check_bearer_auth(&state, &headers)?;
    let bytes = read_bounded(&state, &headers, body, MAX_BODY_BYTES).await?;

    let request = PeerHttpRequest {
        method: "POST",
        path_and_query: PATH_REVOKE_APP_GRANT,
        content_type: Some("application/json"),
        body: &bytes,
        max_response_bytes: MAX_RESPONSE_BYTES,
        timeout: PEER_PROXY_TIMEOUT,
    };
    if let Some(answer) = relayed(&state, &headers, raw_query.as_deref(), request).await? {
        return Ok(answer);
    }

    let req: RevokeAppBody = match serde_json::from_slice(&bytes) {
        Ok(parsed) => parsed,
        Err(_) => {
            return Ok(error_json(
                &state,
                &headers,
                StatusCode::BAD_REQUEST,
                "invalid_json",
                "Invalid JSON body for app grant revocation.",
            ));
        }
    };

    let instance_id = req
        .instance_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("aside")
        .to_owned();

    let resolved = match resolve_aside_instance(&state.data_dir, &instance_id) {
        Ok(r) => r,
        Err(err) => {
            let (status, code, msg) = map_config_err(err);
            return Ok(error_json(&state, &headers, status, code, &msg));
        }
    };
    let cfg = to_aside_config(&resolved);

    let revoke_req = RevokeAppGrantRequest {
        grant_id: req.grant_id,
        agent_id: req.agent_id,
        host_id: req.host_id,
    };
    let outcome = tokio::time::timeout(LOCAL_REVOKE_BUDGET, async {
        let _guard = REVOKE_LOCK.lock().await;
        ext::revoke_app_grant(&cfg, &revoke_req).await
    })
    .await;
    Ok(match outcome {
        Ok(Ok(res)) => finish_no_store(&state, &headers, json_response(StatusCode::OK, json!(res))),
        Ok(Err(err)) => {
            let (status, code) = map_aside_err(&err);
            error_json(
                &state,
                &headers,
                status,
                code,
                &cfg.without_token(&err.to_string()),
            )
        }
        Err(_) => error_json(
            &state,
            &headers,
            StatusCode::GATEWAY_TIMEOUT,
            "revoke_timeout",
            "App grant revocation timed out before completing.",
        ),
    })
}

#[cfg(test)]
#[path = "aside_http_tests.rs"]
mod tests;
