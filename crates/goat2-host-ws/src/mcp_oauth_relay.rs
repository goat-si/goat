//! Another machine's HTTP MCP sign-ins, relayed over Pen 2.
//!
//! The browser runs on the machine the person uses (the home host); a sign-in for a server
//! configured on another machine (the owner) cannot return to the owner's loopback port. So:
//!
//! - The home host's `/api/mcp/oauth/remote/*?machine=<nodeId>` routes (ui token) relay status,
//!   login and revoke to the owner's peer routes (`/peer/mcp/oauth/*`, `ManageSettings`). A login
//!   first opens a loopback listener for that sign-in alone ([crate::mcp_oauth_loopback]; at most
//!   8 per machine and 32 in all, else `too_many_sign_ins`) and names it as the redirect; once the
//!   owner started the sign-in, the listener waits for the answer with the sign-in's `state`.
//! - The listener hands that answer, once, to that machine ([MCP_OAUTH_PEER_COMPLETE_PATH]). The
//!   owner exchanges the code with the PKCE verifier only it holds and keeps the tokens: no token,
//!   client secret or verifier crosses Pen 2. A sign-out of the server closes its listener.
//!
//! An older home host answers the remote routes 404 and an older owner its peer routes 404, so a
//! client never acts on the wrong machine; it shows no sign-in instead.

use std::sync::Arc;
use std::time::Duration;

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
use crate::connectors_http::transfer::login_failure;
use crate::mcp_oauth_http::{
    MAX_BODY_BYTES, McpOAuthHttpState, finish, login_error, oauth_error, read_json, redirect_uri,
    status_for, unauthorized,
};
use crate::mcp_oauth_loopback::{ListenerRefusal, MAX_LISTENER_TTL};
use crate::peer_http_proxy::{PeerHttpRequest, PeerProxyError, proxy_peer_http, valid_machine_id};

/// Discovery, client registration and the code exchange run on the owner: give them time.
const RELAY_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_RELAY_RESPONSE_BYTES: usize = 256 * 1024;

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
    let (relay, machine) = match target {
        Target::Local => {
            let Some(redirect) = redirect_uri(&s) else {
                return oauth_error(&s, &headers, McpOAuthErrorCode::InvalidRequest);
            };
            let server = login.server.clone();
            return match s.api.begin_login(login, &redirect).await {
                Ok(started) => finish(&s, &headers, json_response(StatusCode::OK, started)),
                Err(code) => login_error(&s, &headers, &server, code),
            };
        }
        Target::Remote(relay, machine) => (relay, machine),
    };
    if let Err(code) = login.validate() {
        return oauth_error(&s, &headers, code);
    }
    // The answer returns to a listener of this sign-in alone; dropped before it is armed (any
    // early return below), the listener closes and frees its slot.
    let listener = match s.listeners.reserve(&machine, &login.server).await {
        Ok(listener) => listener,
        Err(ListenerRefusal::Full) => {
            return oauth_error(&s, &headers, McpOAuthErrorCode::TooManySignIns);
        }
        // A newer sign-in or a sign-out of this server came in while this one was opened.
        Err(ListenerRefusal::Replaced) => {
            return oauth_error(&s, &headers, McpOAuthErrorCode::InvalidState);
        }
        Err(ListenerRefusal::Bind) => {
            return finish(
                &s,
                &headers,
                json_response(
                    StatusCode::SERVICE_UNAVAILABLE,
                    json!({"code": "callback_unavailable",
                           "message": "GOAT could not open a sign-in callback on this machine."}),
                ),
            );
        }
    };
    let request = McpOAuthPeerLoginRequest {
        login,
        redirect_uri: listener.redirect_uri(),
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
    // The listener waits for the answer with this state.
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
        .map_or(MAX_LISTENER_TTL, Duration::from_millis)
        .min(MAX_LISTENER_TTL);
    // A newer sign-in or a sign-out of this server while the owner started it: its link is dead.
    if !listener.arm(state, ttl, relay) {
        return oauth_error(&s, &headers, McpOAuthErrorCode::InvalidState);
    }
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
        Target::Local => match s
            .api
            .revoke_account(&req.server, req.account_id.as_deref())
            .await
        {
            Ok(()) => finish(&s, &headers, json_response(StatusCode::OK, s.api.status())),
            Err(code) => oauth_error(&s, &headers, code),
        },
        Target::Remote(relay, machine) => {
            // A sign-out ends a sign-in still waiting for the browser.
            s.listeners.cancel(&machine, &req.server).await;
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
    let server = req.login.server.clone();
    match api.begin_login(req.login, &req.redirect_uri).await {
        Ok(started) => json_response(StatusCode::OK, started),
        Err(code) => login_failure(&*api, &server, code, status_for(code)),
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
    match api
        .revoke_account(&req.server, req.account_id.as_deref())
        .await
    {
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
