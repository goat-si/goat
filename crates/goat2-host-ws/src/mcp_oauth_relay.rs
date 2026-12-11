//! Another machine's HTTP MCP sign-ins, relayed over Pen 2.
//!
//! The browser runs on the machine the person uses (the home host); a sign-in for a server
//! configured on another machine (the owner) cannot return to the owner's loopback port. So:
//!
//! - The home host's `/api/mcp/oauth/remote/*?machine=<nodeId>` routes (ui token) relay status,
//!   login and revoke to the owner's peer routes (`/peer/mcp/oauth/*`, `ManageSettings`). A login
//!   names the home host's own loopback callback as its redirect, and the home host remembers which
//!   machine the sign-in's single-use `state` belongs to.
//! - The home host's callback hands an answer whose `state` it relayed to that machine
//!   ([MCP_OAUTH_PEER_COMPLETE_PATH]). The owner exchanges the code with the PKCE verifier only it
//!   holds and keeps the tokens: no token, client secret or verifier crosses Pen 2.
//!
//! An older home host answers the remote routes 404 and an older owner its peer routes 404, so a
//! client never acts on the wrong machine; it shows no sign-in instead.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use goat2_contracts::{
    MCP_OAUTH_PEER_COMPLETE_PATH, MCP_OAUTH_PEER_LOGIN_PATH, MCP_OAUTH_PEER_REVOKE_PATH,
    MCP_OAUTH_PEER_STATUS_PATH, McpOAuthErrorBody, McpOAuthErrorCode, McpOAuthLoginRequest,
    McpOAuthLoginResponse, McpOAuthPeerCompleteRequest, McpOAuthPeerCompleteResponse,
    McpOAuthPeerLoginRequest, McpOAuthRevokeRequest,
};
use goat2_host_ports::mcp_oauth::{McpOAuthApi, McpOAuthCallback};
use serde_json::json;

use crate::account_http::{auth_ok, json_response, read_bounded_body};
use crate::api::WsHost;
use crate::mcp_oauth_http::{
    MAX_BODY_BYTES, McpOAuthHttpState, finish, oauth_error, read_json, redirect_uri, status_for,
    unauthorized,
};
use crate::peer_http_proxy::{PeerHttpRequest, PeerProxyError, proxy_peer_http, valid_machine_id};

/// Discovery, client registration and the code exchange run on the owner: give them time.
const RELAY_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_RELAY_RESPONSE_BYTES: usize = 256 * 1024;
/// Relayed sign-ins remembered at once; the one that expires first makes room.
const MAX_RELAYED: usize = 64;
const DEFAULT_RELAY_TTL: Duration = Duration::from_secs(10 * 60);
const MAX_RELAY_TTL: Duration = Duration::from_secs(30 * 60);

/// Why a relayed call got no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayFailure {
    Unreachable,
    Timeout,
    Invalid,
}

/// The owner's answer: its status, whether the body is JSON, and the body.
#[derive(Debug, Clone)]
pub struct RelayAnswer {
    pub status: StatusCode,
    pub json: bool,
    pub body: Vec<u8>,
}

/// How the home host reaches another machine's peer routes.
#[async_trait]
pub trait McpOAuthRelay: Send + Sync + 'static {
    /// Whether `machine` is this host itself (its routes then answer locally).
    fn is_this_machine(&self, machine: &str) -> bool;
    /// One request to `machine`'s peer route `path` (a JSON body for `POST`).
    async fn call(
        &self,
        machine: &str,
        method: &'static str,
        path: &'static str,
        body: Option<Vec<u8>>,
    ) -> Result<RelayAnswer, RelayFailure>;
}

/// The relay over a bound Pen 2 peer stream ([proxy_peer_http]).
pub(crate) struct PenRelay(pub(crate) Arc<dyn WsHost>);

#[async_trait]
impl McpOAuthRelay for PenRelay {
    fn is_this_machine(&self, machine: &str) -> bool {
        self.0
            .this_machine()
            .is_some_and(|local| local.node_id == machine)
    }

    async fn call(
        &self,
        machine: &str,
        method: &'static str,
        path: &'static str,
        body: Option<Vec<u8>>,
    ) -> Result<RelayAnswer, RelayFailure> {
        let resp = proxy_peer_http(
            &*self.0,
            machine,
            PeerHttpRequest {
                method,
                path_and_query: path,
                content_type: body.as_ref().map(|_| "application/json"),
                body: body.as_deref().unwrap_or(&[]),
                max_response_bytes: MAX_RELAY_RESPONSE_BYTES,
                timeout: RELAY_TIMEOUT,
            },
        )
        .await
        .map_err(|e| match e {
            PeerProxyError::Unavailable => RelayFailure::Unreachable,
            PeerProxyError::Timeout => RelayFailure::Timeout,
            PeerProxyError::BadGateway | PeerProxyError::PayloadTooLarge => RelayFailure::Invalid,
        })?;
        let json = resp
            .content_type
            .as_deref()
            .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("application/json"));
        Ok(RelayAnswer {
            status: resp.status,
            json,
            body: resp.body,
        })
    }
}

/// The sign-ins this host relayed: their single-use `state` -> the machine they belong to.
#[derive(Default)]
pub(crate) struct RelayedSignIns(Mutex<HashMap<String, (String, Instant)>>);

impl RelayedSignIns {
    fn remember(&self, state: String, machine: String, ttl: Duration) {
        let now = Instant::now();
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, (_, until)| *until > now);
        if map.len() >= MAX_RELAYED
            && let Some(first) = map
                .iter()
                .min_by_key(|(_, (_, until))| *until)
                .map(|(k, _)| k.clone())
        {
            map.remove(&first);
        }
        map.insert(state, (machine, now + ttl));
    }

    /// The machine a relayed, unexpired `state` belongs to; it is forgotten (single use).
    fn take(&self, state: &str) -> Option<String> {
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let (machine, until) = map.remove(state)?;
        (until > Instant::now()).then_some(machine)
    }
}

/// The routes this file adds to the home host's `/api/mcp/oauth/*` router.
pub(crate) fn remote_routes(router: Router<McpOAuthHttpState>) -> Router<McpOAuthHttpState> {
    use crate::mcp_oauth_http::{preflight_get, preflight_post};
    router
        .route(
            goat2_contracts::MCP_OAUTH_REMOTE_STATUS_PATH,
            get(remote_status).options(preflight_get),
        )
        .route(
            goat2_contracts::MCP_OAUTH_REMOTE_LOGIN_PATH,
            post(remote_login).options(preflight_post),
        )
        .route(
            goat2_contracts::MCP_OAUTH_REMOTE_REVOKE_PATH,
            post(remote_revoke).options(preflight_post),
        )
}

/// The one `machine` query parameter (a valid node id), else None.
fn machine_of(query: Option<&str>) -> Option<String> {
    let mut machine = None;
    for (k, v) in url::form_urlencoded::parse(query.unwrap_or("").as_bytes()) {
        if k == "machine" {
            if machine.is_some() || !valid_machine_id(&v) {
                return None;
            }
            machine = Some(v.into_owned());
        }
    }
    machine
}

enum Target {
    Local,
    Remote(Arc<dyn McpOAuthRelay>, String),
}

fn target(s: &McpOAuthHttpState, query: Option<&str>) -> Option<Target> {
    let machine = machine_of(query)?;
    let relay = s.relay.clone()?;
    Some(if relay.is_this_machine(&machine) {
        Target::Local
    } else {
        Target::Remote(relay, machine)
    })
}

fn relay_failure(s: &McpOAuthHttpState, headers: &HeaderMap, failure: RelayFailure) -> Response {
    let (status, code, message) = match failure {
        RelayFailure::Unreachable => (
            StatusCode::SERVICE_UNAVAILABLE,
            "remote_unavailable",
            "The remote machine is currently unreachable.",
        ),
        RelayFailure::Timeout => (
            StatusCode::GATEWAY_TIMEOUT,
            "remote_timeout",
            "The remote machine did not answer in time.",
        ),
        RelayFailure::Invalid => (
            StatusCode::BAD_GATEWAY,
            "remote_error",
            "The remote machine returned an invalid response.",
        ),
    };
    finish(
        s,
        headers,
        json_response(status, json!({"code": code, "message": message})),
    )
}

/// The owner's JSON answer as is; a non-JSON answer (an older GOAT without the peer routes) as
/// `remote_outdated`.
fn pass_through(s: &McpOAuthHttpState, headers: &HeaderMap, answer: RelayAnswer) -> Response {
    let parsed = answer
        .json
        .then(|| serde_json::from_slice::<serde_json::Value>(&answer.body).ok())
        .flatten();
    let Some(value) = parsed else {
        // The owner's peer routes refuse this machine (it lacks `ManageSettings` there).
        if answer.status == StatusCode::FORBIDDEN {
            return finish(
                s,
                headers,
                json_response(
                    StatusCode::FORBIDDEN,
                    json!({"code": "remote_forbidden",
                           "message": "That machine does not let this one change its settings."}),
                ),
            );
        }
        return finish(
            s,
            headers,
            json_response(
                StatusCode::NOT_IMPLEMENTED,
                json!({"code": "remote_outdated",
                       "message": "Update GOAT on that machine to sign in to its MCP servers from here."}),
            ),
        );
    };
    finish(s, headers, json_response(answer.status, value))
}

async fn remote_status(
    State(s): State<McpOAuthHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    if !auth_ok(&headers, &s.ui_token) {
        return unauthorized(&s, &headers);
    }
    match target(&s, query.as_deref()) {
        None => oauth_error(&s, &headers, McpOAuthErrorCode::InvalidRequest),
        Some(Target::Local) => finish(&s, &headers, json_response(StatusCode::OK, s.api.status())),
        Some(Target::Remote(relay, machine)) => {
            match relay
                .call(&machine, "GET", MCP_OAUTH_PEER_STATUS_PATH, None)
                .await
            {
                Ok(answer) => pass_through(&s, &headers, answer),
                Err(failure) => relay_failure(&s, &headers, failure),
            }
        }
    }
}

async fn remote_login(
    State(s): State<McpOAuthHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if !auth_ok(&headers, &s.ui_token) {
        return unauthorized(&s, &headers);
    }
    let Some(target) = target(&s, query.as_deref()) else {
        return oauth_error(&s, &headers, McpOAuthErrorCode::InvalidRequest);
    };
    let login: McpOAuthLoginRequest = match read_json(&s, &headers, body).await {
        Ok(req) => req,
        Err(resp) => return resp,
    };
    let Some(redirect) = redirect_uri(&s) else {
        return oauth_error(&s, &headers, McpOAuthErrorCode::InvalidRequest);
    };
    let (relay, machine) = match target {
        Target::Local => {
            return match s.api.begin_login(login, &redirect).await {
                Ok(started) => finish(&s, &headers, json_response(StatusCode::OK, started)),
                Err(code) => oauth_error(&s, &headers, code),
            };
        }
        Target::Remote(relay, machine) => (relay, machine),
    };
    let request = McpOAuthPeerLoginRequest {
        login,
        redirect_uri: redirect,
    };
    if let Err(code) = request.validate() {
        return oauth_error(&s, &headers, code);
    }
    let Ok(body) = serde_json::to_vec(&request) else {
        return oauth_error(&s, &headers, McpOAuthErrorCode::InvalidRequest);
    };
    let answer = match relay
        .call(&machine, "POST", MCP_OAUTH_PEER_LOGIN_PATH, Some(body))
        .await
    {
        Ok(answer) => answer,
        Err(failure) => return relay_failure(&s, &headers, failure),
    };
    if answer.status != StatusCode::OK || !answer.json {
        return pass_through(&s, &headers, answer);
    }
    let Ok(started) = serde_json::from_slice::<McpOAuthLoginResponse>(&answer.body) else {
        return relay_failure(&s, &headers, RelayFailure::Invalid);
    };
    // The answer returns here with this state: remember whose sign-in it is.
    let Some(state) = url::Url::parse(&started.authorization_url)
        .ok()
        .and_then(|url| {
            url.query_pairs()
                .find(|(k, _)| k == "state")
                .map(|(_, v)| v.into_owned())
        })
        .filter(|state| !state.is_empty())
    else {
        return oauth_error(&s, &headers, McpOAuthErrorCode::InvalidState);
    };
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    let ttl = u64::try_from(started.expires_at_ms.saturating_sub(now_ms))
        .ok()
        .filter(|ms| *ms > 0)
        .map_or(DEFAULT_RELAY_TTL, Duration::from_millis)
        .min(MAX_RELAY_TTL);
    s.relayed.remember(state, machine, ttl);
    finish(&s, &headers, json_response(StatusCode::OK, started))
}

async fn remote_revoke(
    State(s): State<McpOAuthHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if !auth_ok(&headers, &s.ui_token) {
        return unauthorized(&s, &headers);
    }
    let Some(target) = target(&s, query.as_deref()) else {
        return oauth_error(&s, &headers, McpOAuthErrorCode::InvalidRequest);
    };
    let req: McpOAuthRevokeRequest = match read_json(&s, &headers, body).await {
        Ok(req) => req,
        Err(resp) => return resp,
    };
    if !goat2_contracts::is_valid_mcp_server_name(&req.server) {
        return oauth_error(&s, &headers, McpOAuthErrorCode::InvalidRequest);
    }
    match target {
        Target::Local => match s.api.revoke(&req.server).await {
            Ok(()) => finish(&s, &headers, json_response(StatusCode::OK, s.api.status())),
            Err(code) => oauth_error(&s, &headers, code),
        },
        Target::Remote(relay, machine) => {
            let Ok(body) = serde_json::to_vec(&req) else {
                return oauth_error(&s, &headers, McpOAuthErrorCode::InvalidRequest);
            };
            match relay
                .call(&machine, "POST", MCP_OAUTH_PEER_REVOKE_PATH, Some(body))
                .await
            {
                Ok(answer) => pass_through(&s, &headers, answer),
                Err(failure) => relay_failure(&s, &headers, failure),
            }
        }
    }
}

/// The home host's callback for a sign-in it relayed: None when `cb`'s state is not one (the
/// callback then finishes a sign-in of this host), else the server signed in or a fixed message.
pub(crate) async fn complete_relayed(
    s: &McpOAuthHttpState,
    cb: &McpOAuthCallback,
) -> Option<Result<String, &'static str>> {
    let relay = s.relay.clone()?;
    let machine = s.relayed.take(cb.state.as_deref()?)?;
    const UNFINISHED: &str = "The machine this sign-in belongs to could not finish it.";
    let request = McpOAuthPeerCompleteRequest {
        state: cb.state.clone(),
        code: cb.code.clone(),
        iss: cb.iss.clone(),
        error: cb.error.clone(),
    };
    let Ok(body) = serde_json::to_vec(&request) else {
        return Some(Err(UNFINISHED));
    };
    let Ok(answer) = relay
        .call(&machine, "POST", MCP_OAUTH_PEER_COMPLETE_PATH, Some(body))
        .await
    else {
        return Some(Err(UNFINISHED));
    };
    if answer.status == StatusCode::OK
        && let Ok(done) = serde_json::from_slice::<McpOAuthPeerCompleteResponse>(&answer.body)
    {
        return Some(Ok(done.server));
    }
    Some(Err(serde_json::from_slice::<McpOAuthErrorBody>(
        &answer.body,
    )
    .map_or(UNFINISHED, |e| e.error.message())))
}

/// The owner's peer routes (served on the Pen 2 peer router behind `ManageSettings`).
pub fn peer_router(api: Arc<dyn McpOAuthApi>) -> Router {
    Router::new()
        .route(MCP_OAUTH_PEER_STATUS_PATH, get(peer_status))
        .route(MCP_OAUTH_PEER_LOGIN_PATH, post(peer_login))
        .route(MCP_OAUTH_PEER_REVOKE_PATH, post(peer_revoke))
        .route(MCP_OAUTH_PEER_COMPLETE_PATH, post(peer_complete))
        .with_state(api)
}

fn peer_error(code: McpOAuthErrorCode) -> Response {
    json_response(status_for(code), McpOAuthErrorBody::from(code))
}

async fn peer_json<T: serde::de::DeserializeOwned>(
    headers: &HeaderMap,
    body: Body,
) -> Result<T, Response> {
    let bytes = read_bounded_body(headers, body, MAX_BODY_BYTES)
        .await
        .map_err(|resp| *resp)?;
    serde_json::from_slice(&bytes).map_err(|_| peer_error(McpOAuthErrorCode::InvalidRequest))
}

async fn peer_status(State(api): State<Arc<dyn McpOAuthApi>>) -> Response {
    json_response(StatusCode::OK, api.status())
}

async fn peer_login(
    State(api): State<Arc<dyn McpOAuthApi>>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let req: McpOAuthPeerLoginRequest = match peer_json(&headers, body).await {
        Ok(req) => req,
        Err(resp) => return resp,
    };
    if let Err(code) = req.validate() {
        return peer_error(code);
    }
    match api.begin_login(req.login, &req.redirect_uri).await {
        Ok(started) => json_response(StatusCode::OK, started),
        Err(code) => peer_error(code),
    }
}

async fn peer_revoke(
    State(api): State<Arc<dyn McpOAuthApi>>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let req: McpOAuthRevokeRequest = match peer_json(&headers, body).await {
        Ok(req) => req,
        Err(resp) => return resp,
    };
    if !goat2_contracts::is_valid_mcp_server_name(&req.server) {
        return peer_error(McpOAuthErrorCode::InvalidRequest);
    }
    match api.revoke(&req.server).await {
        Ok(()) => json_response(StatusCode::OK, api.status()),
        Err(code) => peer_error(code),
    }
}

async fn peer_complete(
    State(api): State<Arc<dyn McpOAuthApi>>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let req: McpOAuthPeerCompleteRequest = match peer_json(&headers, body).await {
        Ok(req) => req,
        Err(resp) => return resp,
    };
    let cb = McpOAuthCallback {
        state: req.state,
        code: req.code,
        iss: req.iss,
        error: req.error,
    };
    match api.complete_login(cb).await {
        Ok(server) => json_response(StatusCode::OK, McpOAuthPeerCompleteResponse { server }),
        Err(code) => peer_error(code),
    }
}

#[cfg(test)]
#[path = "mcp_oauth_relay_tests.rs"]
mod tests;
