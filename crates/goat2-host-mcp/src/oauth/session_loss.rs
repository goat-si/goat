//! A server that ended an engine's MCP session (HTTP 404 to a request that names it): the gateway opens a new one with
//! what the engine sent at its start and sends the refused request once more. The engine keeps the session id it has,
//! and the gateway puts the server's in its place.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::Instant;

use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::Response;
use goat2_acp_mcp_bridge::session_recovery::{
    HANDSHAKE_TIMEOUT, RECOVERY_ID, RecoveryBreaker, initialize_again, initialized, same_version,
};
use serde_json::{Value, json};

use super::McpOAuthBroker;
use super::gateway::{Upstream, read_answer, refusal};
use super::host_call::HostCall;
use super::refusal_text::server_label;
use super::replay_gate::ReplayGate;
use crate::mcp::events::{McpEventInput, McpEventKind, global_mcp_event_bus};

const SESSION_ID: &str = "mcp-session-id";
const VERSION: &str = "mcp-protocol-version";
/// Sessions of one gateway token that can be opened again; the oldest is forgotten past this.
const MAX_SESSIONS: usize = 16;
const MAX_PARAMS_BYTES: usize = 64 * 1024;

/// The sessions an engine opened through one gateway token.
#[derive(Default)]
pub(super) struct UpstreamSessions {
    open: Mutex<VecDeque<Opened>>,
    /// Held while one is opened again, so calls that lost the same one wait for it.
    reopening: tokio::sync::Mutex<()>,
}

#[derive(Clone)]
struct Opened {
    /// The id the engine holds.
    engine: HeaderValue,
    /// The server's id now, None when its new session has none.
    server: Option<HeaderValue>,
    /// Of the engine's `initialize`.
    params: Value,
}

impl UpstreamSessions {
    fn open(&self) -> std::sync::MutexGuard<'_, VecDeque<Opened>> {
        self.open.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The server answered an `initialize` with this session.
    pub(super) fn remember(&self, answer: &HeaderMap, params: Option<&Value>) {
        let (Some(id), Some(params)) = (answer.get(SESSION_ID), params) else {
            return;
        };
        if params.to_string().len() > MAX_PARAMS_BYTES {
            return;
        }
        let mut open = self.open();
        open.retain(|s| s.engine != id);
        if open.len() >= MAX_SESSIONS {
            open.pop_front();
        }
        open.push_back(Opened {
            engine: id.clone(),
            server: Some(id.clone()),
            params: params.clone(),
        });
    }

    fn of(&self, engine: &HeaderValue) -> Option<Opened> {
        self.open().iter().find(|s| s.engine == engine).cloned()
    }

    /// Puts the server's session id in the place of the engine's. Returns the engine's.
    pub(super) fn route(&self, headers: &mut HeaderMap) -> Option<HeaderValue> {
        let engine = headers.get(SESSION_ID)?.clone();
        if let Some(session) = self.of(&engine) {
            headers.remove(SESSION_ID);
            if let Some(server) = session.server {
                headers.insert(SESSION_ID, server);
            }
        }
        Some(engine)
    }

    /// Puts the engine's session id back into an answer.
    pub(super) fn route_back(&self, engine: &HeaderValue, answer: &mut HeaderMap) {
        if let Some(id) = answer.get_mut(SESSION_ID)
            && self.of(engine).and_then(|s| s.server).as_ref() == Some(id)
        {
            *id = engine.clone();
        }
    }

    /// The engine ends the session it names in headers, which then name the server's. From here on the gateway does
    /// not know it, so no new one is opened for it.
    pub(super) fn end(&self, headers: &mut HeaderMap) {
        let mut open = self.open();
        let Some(at) = headers
            .get(SESSION_ID)
            .and_then(|engine| open.iter().position(|s| s.engine == engine))
        else {
            return;
        };
        headers.remove(SESSION_ID);
        if let Some(server) = open.remove(at).and_then(|session| session.server) {
            headers.insert(SESSION_ID, server);
        }
    }

    /// Puts a new session of the server in the place of the lost one. False when the engine ended it meanwhile.
    fn reopened(&self, engine: &HeaderValue, server: Option<HeaderValue>) -> bool {
        let mut open = self.open();
        let session = open.iter_mut().find(|s| s.engine == engine);
        session.map(|session| session.server = server).is_some()
    }
}

/// By server: how often opening a session again failed in a row, for all threads.
#[derive(Default)]
pub(super) struct Breakers(Mutex<HashMap<String, RecoveryBreaker>>);

impl McpOAuthBroker {
    fn breaker<T>(&self, server: &str, act: impl FnOnce(&mut RecoveryBreaker) -> T) -> T {
        let breakers = &self.session_breakers.0;
        let mut breakers = breakers.lock().unwrap_or_else(|e| e.into_inner());
        act(breakers.entry(server.to_owned()).or_default())
    }
}

/// Tells whoever watches `mcp.events` about the state of an external server.
pub(super) fn publish(server: &str, payload: Value) {
    global_mcp_event_bus().publish(McpEventInput {
        server_name: server_label(server).into_owned(),
        kind: McpEventKind::ServerStateChanged,
        method: None,
        uri: None,
        payload,
        at_ms: None,
    });
}

fn note(server: &str, state: &'static str, since: Instant) {
    let took_ms = u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX);
    tracing::info!(server = %server_label(server), state, took_ms, "an MCP server ended a session");
    publish(
        server,
        json!({"state": state, "status": 404, "tookMs": took_ms}),
    );
}

/// One gateway call's chance to outlive its session. There is one per call.
pub(super) struct SecondChance<'a> {
    /// The session id the engine sent. None when the request must not be repeated or was repeated already.
    pub(super) engine: Option<HeaderValue>,
    pub(super) headers: &'a HeaderMap,
    pub(super) gate: &'a ReplayGate<'a>,
}

impl SecondChance<'_> {
    /// resp, or the answer to the same request in a new session when resp says that the session is over.
    #[allow(clippy::result_large_err)] // -- the error is the HTTP answer, as elsewhere in the gateway
    pub(super) async fn take(
        &mut self,
        up: &Upstream<'_>,
        call: &mut HostCall,
        authorization: Option<&str>,
        resp: reqwest::Response,
    ) -> Result<reqwest::Response, Response> {
        // A request that named no session to the server lost none.
        if resp.status() != reqwest::StatusCode::NOT_FOUND || !call.headers.contains_key(SESSION_ID)
        {
            return Ok(resp);
        }
        let Some(engine) = self.engine.take() else {
            return Ok(resp);
        };
        let since = Instant::now();
        let server = call.server().to_owned();
        let broker = call.broker.clone();
        if !reopen(call, &engine, since).await {
            return Ok(resp);
        }
        let mut headers = self.headers.clone();
        headers.insert(SESSION_ID, engine);
        call.session().upstream.route(&mut headers);
        call.headers = HostCall::session_headers(&headers);
        // discipline-allow: suppression-reason the error is the HTTP answer, as elsewhere in the gateway
        #[allow(clippy::result_large_err)]
        let allowed = || {
            self.gate.check()?;
            if call.still_allowed() {
                return Ok(());
            }
            // The sign-in, the address or the registration of the server changed.
            let shown = server_label(&server);
            let message = format!("This thread may not use the MCP server '{shown}' any more.");
            let code = "mcp_oauth_scope_denied";
            Err(refusal(StatusCode::FORBIDDEN, code, message))
        };
        let up = up.with_headers(&headers);
        let resp = up.send_again(authorization, allowed).await?;
        let lost = resp.status() == reqwest::StatusCode::NOT_FOUND;
        let state = broker.breaker(&server, |breaker| {
            if lost {
                breaker.failed(Instant::now());
                "session_recovery_failed"
            } else {
                breaker.succeeded();
                "session_recovered"
            }
        });
        note(&server, state, since);
        Ok(resp)
    }
}

/// Opens the session the call lost again, unless another call did. False when the server's 404 stands.
async fn reopen(call: &HostCall, engine: &HeaderValue, since: Instant) -> bool {
    let sessions = &call.session().upstream;
    let _one = sessions.reopening.lock().await;
    // The gateway saw no start of an unknown one, so it cannot repeat it.
    let Some(session) = sessions.of(engine) else {
        return false;
    };
    if session.server.as_ref() != call.headers.get(SESSION_ID) {
        return true;
    }
    let (broker, server) = (call.broker(), call.server());
    if !broker.breaker(server, |breaker| breaker.admits(Instant::now())) {
        note(server, "session_recovery_paused", since);
        return false;
    }
    let opened = tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake(call, &session.params)).await;
    let Ok(Some(id)) = opened else {
        if call.still_allowed() {
            broker.breaker(server, |breaker| breaker.failed(Instant::now()));
            note(server, "session_recovery_failed", since);
        }
        return false;
    };
    if !sessions.reopened(engine, id.clone()) {
        // The engine ended the session while its new one was opened: nobody would end that.
        if let Some(id) = id {
            let mut left = call.clone();
            left.headers.insert(SESSION_ID, id);
            left.end_session().await;
        }
        return false;
    }
    call.session().forget_requests();
    true
}

/// The server's id of a new session (None inside when it names none), or None when it opens none the engine can use.
async fn handshake(call: &HostCall, params: &Value) -> Option<Option<HeaderValue>> {
    let mut fresh = call.clone();
    fresh.headers.clear();
    let ok = |resp: &reqwest::Response| resp.status().is_success();
    let resp = fresh.post(&initialize_again(params)).await.filter(ok)?;
    let id = resp.headers().get(SESSION_ID).cloned();
    let answer = read_answer(resp, &json!(RECOVERY_ID)).await?;
    let held = call.headers.get(VERSION).and_then(|v| v.to_str().ok());
    let version = same_version(&answer, held)?;
    if let Some(id) = &id {
        fresh.headers.insert(SESSION_ID, id.clone());
    }
    let version = HeaderValue::from_str(&version).ok()?;
    fresh.headers.insert(VERSION, version);
    fresh.post(&initialized()).await.filter(ok)?;
    Some(id)
}
