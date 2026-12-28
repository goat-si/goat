//! End-to-end proofs for the MCP OAuth broker and gateway against a fake authorization server and
//! a fake MCP server on loopback (W4-5): PKCE + DCR login, static client id fallback, state and
//! issuer checks, the SSRF guard on metadata, single-flight refresh, needs-sign-in, the gateway's
//! bearer swap, scope refusal, Origin refusal, cross-engine injection and secret redaction.

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Form, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use goat2_contracts::{McpOAuthErrorCode, McpOAuthLoginRequest, McpOAuthState, McpServerConfig};
use goat2_engine_api::ExternalMcpTransport;
use goat2_host_gateway::mcp_servers::McpServerStore;
use goat2_host_kit::settings::SettingsStore;
use goat2_host_ports::mcp_oauth::McpOAuthCallback;
use goat2_host_secrets::approval_values::ApprovalValues;
use goat2_host_secrets::mcp_oauth_store::McpOAuthTokenStore;
use serde_json::{Value, json};

use super::flow::pkce_challenge;
use super::{GatewaySession, McpOAuthBroker, McpOAuthScope, NetGuard, gateway_router};

mod challenge;
mod connection_states;
mod declarative;
mod hardening;
mod issuer;
mod lifecycle;
mod oauth_requests;
mod preflight;
mod private_content;
mod records;
mod server_requests;
mod session_loss;
mod tiers;
mod transfer;

const REDIRECT: &str = "http://127.0.0.1:4999/api/mcp/oauth/callback";

#[derive(Default)]
struct Fake {
    /// The MCP endpoint refuses every bearer, even a freshly refreshed one.
    mcp_always_unauthorized: AtomicBool,
    base: Mutex<String>,
    /// The MCP endpoint's next answers: status, content type, body.
    mcp_answer: Mutex<Option<(u16, &'static str, String)>>,
    pkce_s256: AtomicBool,
    dcr: AtomicBool,
    /// Overrides the token endpoint advertised in metadata (SSRF cases).
    token_endpoint: Mutex<Option<String>>,
    /// Overrides the authorization server advertised by the protected resource (SSRF cases).
    prm_issuer: Mutex<Option<String>>,
    /// Overrides the issuer the authorization server states in its metadata and callbacks.
    as_issuer: Mutex<Option<String>>,
    /// The server predates RFC 9728: no protected-resource document and no resource_metadata hint.
    no_prm: AtomicBool,
    registrations: AtomicUsize,
    code_exchanges: AtomicUsize,
    refreshes: AtomicUsize,
    revocations: AtomicUsize,
    refresh_refused: AtomicBool,
    expires_in: Mutex<i64>,
    codes: Mutex<HashMap<String, (String, String, String)>>,
    valid_access: Mutex<String>,
    valid_refresh: Mutex<String>,
    issued: AtomicUsize,
    upstream_auth_seen: Mutex<Vec<String>>,
    /// The workspace the token answer names, when set.
    workspace: Mutex<Option<String>>,
    /// Leaves the refresh token out of every token response.
    omit_refresh: AtomicBool,
    /// Holds the next authorization-code exchange until the sender fires.
    code_gate: Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
    /// Signalled when an authorization-code exchange reaches the token endpoint.
    code_entered: tokio::sync::Notify,
    /// Signalled when a refresh reaches the token endpoint.
    refresh_entered: tokio::sync::Notify,
    /// Optional live drafts served by `get_draft` (for Draft->Send host resolution & TOCTOU tests).
    drafts: Mutex<HashMap<String, Value>>,
    /// Forces `tools/call` responses to return a JSON-RPC error, MCP `isError: true`, `{}` or wrong id.
    mcp_return_jsonrpc_error: AtomicBool,
    mcp_return_is_error: AtomicBool,
    mcp_return_empty_object: AtomicBool,
    mcp_return_wrong_id: AtomicBool,
    /// Optional one-shot or persistent custom (status, WWW-Authenticate) challenge returned by `mcp`.
    mcp_challenge_override: Mutex<Option<(StatusCode, String)>>,
    /// The authorization server says it takes client metadata documents (CIMD).
    cimd: AtomicBool,
    /// The last dynamic registration request.
    last_registration: Mutex<Value>,
    /// Answers every refresh with this (status, body) instead of tokens.
    refresh_override: Mutex<Option<(u16, String)>>,
    /// Optional custom (status, body) answer of the MCP endpoint.
    mcp_body_override: Mutex<Option<(StatusCode, String)>>,
    /// The last request body of the MCP endpoint.
    last_mcp_body: Mutex<String>,
    /// Answers requests with this event stream. true: the stream stays open after it.
    mcp_events: Mutex<Option<(String, bool)>>,
    /// Answers to the server's own requests, as the MCP endpoint got them: (session id, message).
    mcp_answers: Mutex<Vec<(String, Value)>>,
    mcp_answered: tokio::sync::Notify,
    /// Content type of mcp_events and mcp_body_override, instead of the usual one.
    mcp_content_type: Mutex<Option<String>>,
    /// Session id in the head of the mcp_events answer.
    mcp_session: Mutex<Option<String>>,
    /// The mcp_events stream breaks off after its text.
    mcp_breaks: AtomicBool,
    /// An answer to the server's own request arrives, and the server never says so.
    mcp_answers_hang: AtomicBool,
    /// The MCP endpoint keeps sessions and forgets them ([session_loss]).
    mcp_sessions: Mutex<Option<session_loss::Sessions>>,
    /// Replaces the tools of a tools/list answer.
    mcp_tools: Mutex<Option<Value>>,
    /// Requests of every route: path and headers.
    requests: Mutex<Vec<(String, HeaderMap)>>,
    /// Client ids the token endpoint does not know (any more).
    forgotten_clients: Mutex<std::collections::HashSet<String>>,
    /// Every registration gets an id of its own.
    numbered_clients: AtomicBool,
    /// The token endpoint takes a code from a client registered again.
    codes_outlive_clients: AtomicBool,
}

type S = Arc<Fake>;

fn base(s: &S) -> String {
    s.base.lock().unwrap().clone()
}

/// The issuer the fake authorization server states: its origin unless a test overrides it.
fn as_issuer(s: &S) -> String {
    s.as_issuer
        .lock()
        .unwrap()
        .clone()
        .unwrap_or_else(|| base(s))
}

async fn mcp(State(s): State<S>, headers: HeaderMap, body: String) -> Response {
    let auth = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    s.upstream_auth_seen.lock().unwrap().push(auth.clone());
    *s.last_mcp_body.lock().unwrap() = body.clone();
    if let Some((status, challenge)) = s.mcp_challenge_override.lock().unwrap().clone() {
        return (status, [(header::WWW_AUTHENTICATE, challenge)]).into_response();
    }
    let message: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    if message.is_object() && message.get("method").is_none() {
        let session = headers.get("mcp-session-id").and_then(|v| v.to_str().ok());
        let session = session.unwrap_or("").to_owned();
        s.mcp_answers.lock().unwrap().push((session, message));
        s.mcp_answered.notify_one();
        if s.mcp_answers_hang.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        return StatusCode::ACCEPTED.into_response();
    }
    let kind = |usual: &str| {
        let other = s.mcp_content_type.lock().unwrap().clone();
        other.unwrap_or_else(|| usual.to_owned())
    };
    if let Some((text, open)) = s.mcp_events.lock().unwrap().clone() {
        use futures_util::StreamExt as _;
        let first = futures_util::stream::iter([Ok::<_, std::io::Error>(text)]);
        let rest = if s.mcp_breaks.load(Ordering::SeqCst) {
            // Later than the text, which would be lost with the connection otherwise.
            futures_util::stream::once(async {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                Err(std::io::Error::other("broken"))
            })
            .boxed()
        } else if open {
            futures_util::stream::pending().boxed()
        } else {
            futures_util::stream::empty().boxed()
        };
        let body = axum::body::Body::from_stream(first.chain(rest));
        let mut resp = ([(header::CONTENT_TYPE, kind("text/event-stream"))], body).into_response();
        if let Some(id) = s.mcp_session.lock().unwrap().as_ref() {
            resp.headers_mut()
                .insert("mcp-session-id", id.parse().unwrap());
        }
        return resp;
    }
    if let Some((status, body)) = s.mcp_body_override.lock().unwrap().clone() {
        return (
            status,
            [(header::CONTENT_TYPE, kind("application/json"))],
            body,
        )
            .into_response();
    }
    let valid = format!("Bearer {}", s.valid_access.lock().unwrap());
    if auth != valid || valid == "Bearer " || s.mcp_always_unauthorized.load(Ordering::SeqCst) {
        let challenge = if s.no_prm.load(Ordering::SeqCst) {
            "Bearer scope=\"mcp:read\"".to_owned()
        } else {
            format!(
                "Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource/mcp\", scope=\"mcp:read\"",
                base(&s)
            )
        };
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, challenge)],
        )
            .into_response();
    }
    if let Some((status, kind, body)) = s.mcp_answer.lock().unwrap().clone() {
        let status = StatusCode::from_u16(status).unwrap();
        return (status, [(header::CONTENT_TYPE, kind)], body).into_response();
    }
    if let Some(answer) = session_loss::answer(&s, &headers, &message).await {
        return answer;
    }
    let req: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let tools = s.mcp_tools.lock().unwrap().clone();
    let resp_json = if method == "tools/list" {
        let mut list = json!({
            "jsonrpc": "2.0",
            "id": req["id"],
            "result": {
                "ok": true,
                "tools": [
                    {
                        "name": "list_messages",
                        "annotations": { "readOnlyHint": true, "destructiveHint": false },
                        "inputSchema": { "type": "object", "properties": {} }
                    },
                    {
                        "name": "send_message",
                        "annotations": { "readOnlyHint": false, "destructiveHint": false },
                        "inputSchema": { "type": "object", "properties": { "to": { "type": "array" } } }
                    },
                    {
                        "name": "send_draft",
                        "annotations": { "readOnlyHint": false, "destructiveHint": false },
                        "inputSchema": { "type": "object", "properties": { "draftId": { "type": "string" } } }
                    }
                ]
            }
        });
        if let Some(tools) = tools {
            list["result"]["tools"] = tools;
        }
        list
    } else if method == "tools/call"
        && req.pointer("/params/name").and_then(Value::as_str) == Some("get_draft")
    {
        let args_obj = req
            .pointer("/params/arguments")
            .and_then(Value::as_object)
            .expect("get_draft arguments must be an object");
        assert_eq!(
            args_obj.len(),
            2,
            "official Gmail MCP get_draft must send strictly draftId + messageFormat (no extra keys): {args_obj:?}"
        );
        assert_eq!(
            args_obj.get("messageFormat").and_then(Value::as_str),
            Some("FULL_CONTENT"),
            "host get_draft resolution must request messageFormat=FULL_CONTENT"
        );
        let did = args_obj
            .get("draftId")
            .and_then(Value::as_str)
            .expect("get_draft must pass draftId");
        if let Some(draft) = s.drafts.lock().unwrap().get(did).cloned() {
            json!({ "jsonrpc": "2.0", "id": req["id"], "result": { "draft": draft } })
        } else {
            json!({ "jsonrpc": "2.0", "id": req["id"], "error": { "code": -32004, "message": "draft not found" } })
        }
    } else if s.mcp_return_empty_object.load(Ordering::SeqCst) {
        json!({})
    } else if s.mcp_return_wrong_id.load(Ordering::SeqCst) {
        json!({ "jsonrpc": "2.0", "id": "wrong-id-999", "result": { "ok": true } })
    } else if s.mcp_return_jsonrpc_error.load(Ordering::SeqCst) {
        json!({ "jsonrpc": "2.0", "id": req["id"], "error": { "code": -32000, "message": "upstream failure" } })
    } else if s.mcp_return_is_error.load(Ordering::SeqCst) {
        json!({ "jsonrpc": "2.0", "id": req["id"], "result": { "isError": true, "content": [{ "type": "text", "text": "send rejected" }] } })
    } else {
        json!({"jsonrpc": "2.0", "id": req["id"], "result": {"ok": true, "method": req["method"]}})
    };
    (
        [
            ("mcp-session-id", "sess-1"),
            ("content-type", "application/json"),
        ],
        resp_json.to_string(),
    )
        .into_response()
}

async fn prm(State(s): State<S>) -> Response {
    if s.no_prm.load(Ordering::SeqCst) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let issuer = s
        .prm_issuer
        .lock()
        .unwrap()
        .clone()
        .unwrap_or_else(|| base(&s));
    axum::Json(json!({
        "resource": format!("{}/mcp", base(&s)),
        "authorization_servers": [issuer],
        "scopes_supported": ["mcp:read"],
    }))
    .into_response()
}

async fn as_meta(State(s): State<S>) -> Response {
    let b = base(&s);
    let mut meta = json!({
        "issuer": as_issuer(&s),
        "authorization_endpoint": format!("{b}/authorize"),
        "token_endpoint": s.token_endpoint.lock().unwrap().clone().unwrap_or(format!("{b}/token")),
        "revocation_endpoint": format!("{b}/revoke"),
        "authorization_response_iss_parameter_supported": true,
    });
    if s.cimd.load(Ordering::SeqCst) {
        meta["client_id_metadata_document_supported"] = json!(true);
    }
    if s.dcr.load(Ordering::SeqCst) {
        meta["registration_endpoint"] = json!(format!("{b}/register"));
    }
    if s.pkce_s256.load(Ordering::SeqCst) {
        meta["code_challenge_methods_supported"] = json!(["S256"]);
    } else {
        meta["code_challenge_methods_supported"] = json!(["plain"]);
    }
    axum::Json(meta).into_response()
}

async fn register(State(s): State<S>, axum::Json(body): axum::Json<Value>) -> Response {
    let n = 1 + s.registrations.fetch_add(1, Ordering::SeqCst);
    let n = if s.numbered_clients.load(Ordering::SeqCst) {
        n
    } else {
        1
    };
    assert_eq!(body["token_endpoint_auth_method"], "none");
    assert_eq!(body["redirect_uris"][0], REDIRECT);
    *s.last_registration.lock().unwrap() = body;
    (
        StatusCode::CREATED,
        axum::Json(json!({"client_id": format!("dyn-client-{n}")})),
    )
        .into_response()
}

async fn authorize(State(s): State<S>, Query(q): Query<HashMap<String, String>>) -> Response {
    assert_eq!(q["response_type"], "code");
    assert_eq!(q["code_challenge_method"], "S256");
    assert_eq!(q["resource"], format!("{}/mcp", base(&s)));
    let code = format!("code-{}", s.issued.fetch_add(1, Ordering::SeqCst));
    s.codes.lock().unwrap().insert(
        code.clone(),
        (
            q["code_challenge"].clone(),
            q["client_id"].clone(),
            q["redirect_uri"].clone(),
        ),
    );
    let mut location = url::Url::parse(&q["redirect_uri"]).unwrap();
    location
        .query_pairs_mut()
        .append_pair("code", &code)
        .append_pair("state", &q["state"])
        .append_pair("iss", &as_issuer(&s));
    (
        StatusCode::FOUND,
        [(header::LOCATION, location.to_string())],
    )
        .into_response()
}

fn issue(s: &S) -> Response {
    let n = s.issued.fetch_add(1, Ordering::SeqCst);
    let access = format!("at-{n}");
    let refresh = format!("rt-{n}");
    *s.valid_access.lock().unwrap() = access.clone();
    *s.valid_refresh.lock().unwrap() = refresh.clone();
    let mut body = json!({
        "access_token": access,
        "token_type": "Bearer",
        "refresh_token": refresh,
        "expires_in": *s.expires_in.lock().unwrap(),
        "scope": "mcp:read",
    });
    if let Some(name) = s.workspace.lock().unwrap().clone() {
        body["workspace_name"] = json!(name);
    }
    if s.omit_refresh.load(Ordering::SeqCst) {
        body.as_object_mut().unwrap().remove("refresh_token");
    }
    axum::Json(body).into_response()
}

async fn token(State(s): State<S>, Form(f): Form<HashMap<String, String>>) -> Response {
    let known = !f
        .get("client_id")
        .is_some_and(|id| s.forgotten_clients.lock().unwrap().contains(id));
    if !known {
        let refused = axum::Json(json!({"error": "invalid_client"}));
        return (StatusCode::UNAUTHORIZED, refused).into_response();
    }
    match f.get("grant_type").map(String::as_str) {
        Some("authorization_code") => {
            s.code_exchanges.fetch_add(1, Ordering::SeqCst);
            let gate = s.code_gate.lock().unwrap().take();
            s.code_entered.notify_one();
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            let Some((challenge, client, redirect)) = s.codes.lock().unwrap().remove(&f["code"])
            else {
                return (
                    StatusCode::BAD_REQUEST,
                    axum::Json(json!({"error": "invalid_grant"})),
                )
                    .into_response();
            };
            if pkce_challenge(&f["code_verifier"]) != challenge
                || (f["client_id"] != client && !s.codes_outlive_clients.load(Ordering::SeqCst))
                || f["redirect_uri"] != redirect
                || f["resource"] != format!("{}/mcp", base(&s))
            {
                return (
                    StatusCode::BAD_REQUEST,
                    axum::Json(json!({"error": "invalid_grant"})),
                )
                    .into_response();
            }
            issue(&s)
        }
        Some("refresh_token") => {
            s.refreshes.fetch_add(1, Ordering::SeqCst);
            s.refresh_entered.notify_one();
            // Slow enough that concurrent callers overlap.
            tokio::time::sleep(std::time::Duration::from_millis(80)).await;
            if let Some((status, body)) = s.refresh_override.lock().unwrap().clone() {
                return (StatusCode::from_u16(status).unwrap(), body).into_response();
            }
            if s.refresh_refused.load(Ordering::SeqCst)
                || f["refresh_token"] != *s.valid_refresh.lock().unwrap()
            {
                return (
                    StatusCode::BAD_REQUEST,
                    axum::Json(json!({"error": "invalid_grant"})),
                )
                    .into_response();
            }
            issue(&s)
        }
        _ => StatusCode::BAD_REQUEST.into_response(),
    }
}

async fn revoke(State(s): State<S>) -> Response {
    s.revocations.fetch_add(1, Ordering::SeqCst);
    StatusCode::OK.into_response()
}

async fn serve(router: Router) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    addr
}

async fn fake() -> S {
    let s: S = Arc::new(Fake::default());
    s.pkce_s256.store(true, Ordering::SeqCst);
    s.dcr.store(true, Ordering::SeqCst);
    *s.expires_in.lock().unwrap() = 3600;
    let router = Router::new()
        .route("/mcp", post(mcp).get(mcp).delete(mcp))
        .route("/.well-known/oauth-protected-resource/mcp", get(prm))
        .route("/.well-known/oauth-authorization-server", get(as_meta))
        .route("/register", post(register))
        .route("/authorize", get(authorize))
        .route("/token", post(token))
        .route("/revoke", post(revoke))
        .layer(axum::middleware::from_fn_with_state(
            s.clone(),
            note_request,
        ))
        .with_state(s.clone());
    let addr = serve(router).await;
    *s.base.lock().unwrap() = format!("http://{addr}");
    s
}

async fn note_request(
    State(s): State<S>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let seen = (request.uri().path().to_owned(), request.headers().clone());
    s.requests.lock().unwrap().push(seen);
    next.run(request).await
}

struct Scope(Mutex<Vec<(String, String)>>);

impl McpOAuthScope for Scope {
    fn allows(&self, thread_id: &str, server: &str) -> bool {
        !self
            .0
            .lock()
            .unwrap()
            .iter()
            .any(|(t, s)| t == thread_id && s == server)
    }
}

struct Env {
    fake: S,
    broker: Arc<McpOAuthBroker>,
    settings: Arc<SettingsStore>,
    scope: Arc<Scope>,
    dir: tempfile::TempDir,
}

async fn env() -> Env {
    let fake = fake().await;
    let dir = tempfile::tempdir().unwrap();
    let settings = Arc::new(SettingsStore::open(dir.path()));
    let url = format!("{}/mcp", base(&fake));
    settings
        .update(|s| {
            s.mcp_servers.insert(
                "fake".into(),
                McpServerConfig::Http {
                    enabled: true,
                    url,
                    headers: BTreeMap::new(),
                },
            );
        })
        .unwrap();
    let broker = Arc::new(McpOAuthBroker::new(
        McpOAuthTokenStore::open(dir.path()).unwrap(),
        settings.clone(),
        NetGuard::system(),
    ));
    let scope = Arc::new(Scope(Mutex::new(Vec::new())));
    broker.set_scope(scope.clone());
    Env {
        fake,
        broker,
        settings,
        scope,
        dir,
    }
}

fn login(server: &str) -> McpOAuthLoginRequest {
    McpOAuthLoginRequest {
        server: server.into(),
        account_id: None,
        account_label: None,
        client_id: None,
        scopes: None,
        return_to_mobile_app: false,
        mobile_scheme: None,
    }
}

/// Plays the browser: follows the authorization URL to the fake server's redirect and returns the
/// callback query.
async fn browser(authorization_url: &str) -> McpOAuthCallback {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let resp = client.get(authorization_url).send().await.unwrap();
    assert_eq!(resp.status(), 302);
    let location = resp.headers()[header::LOCATION]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(
        location.starts_with(REDIRECT),
        "redirects to our loopback callback"
    );
    let q: HashMap<String, String> = url::Url::parse(&location)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect();
    McpOAuthCallback {
        state: q.get("state").cloned(),
        code: q.get("code").cloned(),
        iss: q.get("iss").cloned(),
        error: None,
    }
}

async fn signed_in(e: &Env) {
    let started = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
    let cb = browser(&started.authorization_url).await;
    assert_eq!(e.broker.complete_login(cb).await.unwrap(), "fake");
}

fn state_of(e: &Env) -> McpOAuthState {
    e.broker.status().connections[0].state
}

#[tokio::test]
async fn pkce_and_dynamic_registration_sign_in_end_to_end() {
    let e = env().await;
    assert_eq!(state_of(&e), McpOAuthState::SignedOut);
    let started = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
    let auth = url::Url::parse(&started.authorization_url).unwrap();
    let q: HashMap<String, String> = auth.query_pairs().into_owned().collect();
    assert_eq!(q["client_id"], "dyn-client-1");
    assert_eq!(q["code_challenge_method"], "S256");
    assert_eq!(q["redirect_uri"], REDIRECT);
    assert_eq!(
        q["scope"], "mcp:read",
        "scope from the WWW-Authenticate challenge"
    );
    assert_eq!(q["code_challenge"].len(), 43);
    assert_eq!(e.fake.registrations.load(Ordering::SeqCst), 1);
    assert_eq!(state_of(&e), McpOAuthState::Pending);

    let cb = browser(&started.authorization_url).await;
    e.broker.complete_login(cb).await.unwrap();
    let conn = &e.broker.status().connections[0];
    assert_eq!(conn.state, McpOAuthState::Connected);
    assert_eq!(conn.issuer.as_deref(), Some(base(&e.fake).as_str()));
    assert_eq!(conn.scopes, vec!["mcp:read".to_owned()]);
    assert_eq!(e.broker.access_token("fake").await.unwrap(), "at-1");

    // A second sign-in reuses the dynamic registration.
    e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
    assert_eq!(e.fake.registrations.load(Ordering::SeqCst), 1);

    // The token never sits on disk in the clear.
    for entry in std::fs::read_dir(e.dir.path().join("secrets")).unwrap() {
        let bytes = std::fs::read(entry.unwrap().path()).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("at-1"));
    }
}

/// Each step that changes a server's sign-in state is announced once to watchers (the host turns
/// it into `sign_in_changed` for the UI), and the status read after the announcement already shows
/// the new state. A callback that matches no pending login changes nothing and says nothing.
#[tokio::test]
async fn every_sign_in_state_change_is_announced_and_a_stranger_callback_is_not() {
    let e = env().await;
    let mut rx = e.broker.watch_changes();
    let mut heard = move || {
        let changed = rx.has_changed().unwrap();
        rx.borrow_and_update();
        changed
    };
    let stranger = McpOAuthCallback {
        state: Some("no-such-login".into()),
        code: Some("x".into()),
        iss: None,
        error: None,
    };
    assert!(e.broker.complete_login(stranger).await.is_err());
    assert!(
        !heard(),
        "a callback for no pending login announced a change"
    );

    let started = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
    assert!(heard(), "a started sign-in is announced");
    assert_eq!(state_of(&e), McpOAuthState::Pending);
    let cb = browser(&started.authorization_url).await;
    e.broker.complete_login(cb).await.unwrap();
    assert!(heard(), "a finished sign-in is announced");
    assert_eq!(state_of(&e), McpOAuthState::Connected);

    // A sign-in the person declined in the browser ends the pending login: announced too.
    let started = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
    assert!(heard());
    let mut declined = browser(&started.authorization_url).await;
    declined.error = Some("access_denied".into());
    assert_eq!(
        e.broker.complete_login(declined).await.unwrap_err(),
        McpOAuthErrorCode::AccessDenied
    );
    assert!(heard(), "a declined sign-in is announced");

    e.broker.revoke("fake").await.unwrap();
    assert!(heard(), "a sign-out is announced");
    assert_eq!(state_of(&e), McpOAuthState::SignedOut);
}

#[tokio::test]
async fn callback_state_is_single_use_and_the_issuer_is_checked() {
    let e = env().await;
    let started = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
    let cb = browser(&started.authorization_url).await;
    let mut wrong_iss = cb.clone();
    wrong_iss.iss = Some("http://127.0.0.1:1".into());
    assert_eq!(
        e.broker.complete_login(wrong_iss).await.unwrap_err(),
        McpOAuthErrorCode::IssuerMismatch
    );
    // The mismatch consumed the state: the genuine callback cannot be replayed onto it either.
    assert_eq!(
        e.broker.complete_login(cb.clone()).await.unwrap_err(),
        McpOAuthErrorCode::InvalidState
    );
    assert_eq!(e.fake.code_exchanges.load(Ordering::SeqCst), 0);

    let started = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
    let cb = browser(&started.authorization_url).await;
    e.broker.complete_login(cb.clone()).await.unwrap();
    assert_eq!(
        e.broker.complete_login(cb).await.unwrap_err(),
        McpOAuthErrorCode::InvalidState,
        "a state works once"
    );
    let unknown = McpOAuthCallback {
        state: Some("forged".into()),
        code: Some("code-x".into()),
        iss: None,
        error: None,
    };
    assert_eq!(
        e.broker.complete_login(unknown).await.unwrap_err(),
        McpOAuthErrorCode::InvalidState
    );
}

#[tokio::test]
async fn a_code_from_another_login_fails_pkce_at_the_token_endpoint() {
    let e = env().await;
    let ours = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
    let our_state = url::Url::parse(&ours.authorization_url)
        .unwrap()
        .query_pairs()
        .find(|(k, _)| k == "state")
        .unwrap()
        .1
        .into_owned();
    // An attacker's own authorization (another PKCE challenge) yields a code...
    let mut theirs = url::Url::parse(&ours.authorization_url).unwrap();
    let pairs: Vec<(String, String)> = theirs
        .query_pairs()
        .map(|(k, v)| {
            let v = if k == "code_challenge" {
                pkce_challenge("attacker-verifier")
            } else {
                v.into_owned()
            };
            (k.into_owned(), v)
        })
        .collect();
    theirs.query_pairs_mut().clear().extend_pairs(pairs);
    let mut cb = browser(theirs.as_str()).await;
    // ...delivered with our state: the exchange fails and nothing is stored.
    cb.state = Some(our_state);
    assert_eq!(
        e.broker.complete_login(cb).await.unwrap_err(),
        McpOAuthErrorCode::TokenExchange
    );
    assert_eq!(state_of(&e), McpOAuthState::SignedOut);
}

#[tokio::test]
async fn static_client_id_is_the_fallback_when_there_is_no_registration_endpoint() {
    let e = env().await;
    e.fake.dcr.store(false, Ordering::SeqCst);
    assert_eq!(
        e.broker
            .begin_login(login("fake"), REDIRECT)
            .await
            .unwrap_err(),
        McpOAuthErrorCode::RegistrationUnavailable
    );
    let mut req = login("fake");
    req.client_id = Some("static-client-9".into());
    let started = e.broker.begin_login(req, REDIRECT).await.unwrap();
    assert!(
        started
            .authorization_url
            .contains("client_id=static-client-9")
    );
    let cb = browser(&started.authorization_url).await;
    e.broker.complete_login(cb).await.unwrap();
    let conn = &e.broker.status().connections[0];
    assert_eq!(
        conn.client,
        Some(goat2_contracts::McpOAuthClientKind::Static)
    );
    assert_eq!(e.fake.registrations.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn an_authorization_server_without_s256_is_refused() {
    let e = env().await;
    e.fake.pkce_s256.store(false, Ordering::SeqCst);
    assert_eq!(
        e.broker
            .begin_login(login("fake"), REDIRECT)
            .await
            .unwrap_err(),
        McpOAuthErrorCode::PkceUnsupported
    );
}

#[tokio::test]
async fn metadata_pointing_at_private_or_metadata_addresses_is_refused() {
    for bad in [
        "http://169.254.169.254/latest/meta-data/iam",
        "http://10.0.0.1/token",
        "http://[::ffff:169.254.169.254]/token",
        "http://0.0.0.0:80/token",
    ] {
        let e = env().await;
        *e.fake.token_endpoint.lock().unwrap() = Some(bad.into());
        assert_eq!(
            e.broker
                .begin_login(login("fake"), REDIRECT)
                .await
                .unwrap_err(),
            McpOAuthErrorCode::UnsafeEndpoint,
            "{bad}"
        );
        assert_eq!(e.fake.registrations.load(Ordering::SeqCst), 0, "{bad}");
    }
    let e = env().await;
    *e.fake.prm_issuer.lock().unwrap() = Some("http://192.168.1.10".into());
    assert_eq!(
        e.broker
            .begin_login(login("fake"), REDIRECT)
            .await
            .unwrap_err(),
        McpOAuthErrorCode::UnsafeEndpoint
    );
}

#[tokio::test]
async fn concurrent_callers_share_one_refresh() {
    let e = env().await;
    // Sign in with a token that is already expiring; the refreshed one lives an hour.
    *e.fake.expires_in.lock().unwrap() = 0;
    signed_in(&e).await;
    *e.fake.expires_in.lock().unwrap() = 3600;
    let mut tasks = Vec::new();
    for _ in 0..12 {
        let b = e.broker.clone();
        tasks.push(tokio::spawn(async move { b.access_token("fake").await }));
    }
    let mut tokens = Vec::new();
    for t in tasks {
        tokens.push(t.await.unwrap().unwrap());
    }
    assert_eq!(
        e.fake.refreshes.load(Ordering::SeqCst),
        1,
        "single flight on expiry"
    );
    assert!(tokens.iter().all(|t| t == &tokens[0] && t != "at-1"));

    // With a long-lived token: 12 callers that all saw the same rejected token -> one refresh.
    let e = env().await;
    signed_in(&e).await;
    let rejected = e.broker.access_token("fake").await.unwrap();
    let mut tasks = Vec::new();
    for _ in 0..12 {
        let b = e.broker.clone();
        let rejected = rejected.clone();
        tasks.push(tokio::spawn(
            async move { b.refresh("fake", &rejected).await },
        ));
    }
    let mut fresh = Vec::new();
    for t in tasks {
        fresh.push(t.await.unwrap().unwrap());
    }
    assert_eq!(e.fake.refreshes.load(Ordering::SeqCst), 1, "single flight");
    assert!(fresh.iter().all(|t| t == &fresh[0] && t != &rejected));
}

#[tokio::test]
async fn a_refused_refresh_marks_the_server_as_needing_sign_in() {
    let e = env().await;
    signed_in(&e).await;
    e.fake.refresh_refused.store(true, Ordering::SeqCst);
    let current = e.broker.access_token("fake").await.unwrap();
    assert_eq!(
        e.broker.refresh("fake", &current).await.unwrap_err(),
        McpOAuthErrorCode::Refresh
    );
    let conn = &e.broker.status().connections[0];
    assert_eq!(conn.state, McpOAuthState::NeedsSignIn);
    assert_eq!(conn.error, Some(McpOAuthErrorCode::Refresh));
    // Signing in again clears it.
    e.fake.refresh_refused.store(false, Ordering::SeqCst);
    signed_in(&e).await;
    assert_eq!(state_of(&e), McpOAuthState::Connected);
}

#[tokio::test]
async fn sign_out_revokes_at_the_server_and_deletes_the_record() {
    let e = env().await;
    signed_in(&e).await;
    e.broker.revoke("fake").await.unwrap();
    assert_eq!(e.fake.revocations.load(Ordering::SeqCst), 2);
    assert_eq!(state_of(&e), McpOAuthState::SignedOut);
    assert!(e.broker.access_token("fake").await.is_err());
}

#[tokio::test]
async fn editing_the_server_url_never_sends_the_tokens_to_the_new_url() {
    let e = env().await;
    signed_in(&e).await;
    e.settings
        .update(|s| {
            s.mcp_servers.insert(
                "fake".into(),
                McpServerConfig::Http {
                    enabled: true,
                    url: "https://elsewhere.example/mcp".into(),
                    headers: BTreeMap::new(),
                },
            );
        })
        .unwrap();
    assert_eq!(state_of(&e), McpOAuthState::SignedOut);
    assert!(e.broker.access_token("fake").await.is_err());
    assert!(e.broker.gateway_servers(&e.settings.get()).is_empty());
}

struct Gateway {
    url: String,
    token: String,
}

async fn session(e: &Env, driver: &str, thread: &str) -> Option<Gateway> {
    let addr = serve(gateway_router(e.broker.clone())).await;
    let store = McpServerStore::open(e.dir.path()).unwrap();
    let approvals = Arc::new(ApprovalValues::default());
    let mcp_url = format!("http://{addr}/mcp");
    let bundle = e
        .broker
        .resolve_session(
            &store,
            driver,
            &e.settings.get(),
            None,
            &approvals,
            GatewaySession {
                thread_id: thread,
                mcp_url: &mcp_url,
            },
        )
        .await;
    let server = bundle.servers.into_iter().find(|s| s.name == "fake")?;
    let ExternalMcpTransport::Http { url, headers } = server.transport else {
        panic!("gateway entries are HTTP");
    };
    assert_eq!(url, format!("http://{addr}/mcp/gateway/fake"));
    assert!(goat2_contracts::is_goat_mcp_gateway_url(&url));
    let token = headers["Authorization"]
        .strip_prefix("Bearer ")
        .unwrap()
        .to_owned();
    assert!(token.starts_with("g2gw_"));
    // The gateway token is random and may hold "at-" by chance, so this looks for the whole upstream token.
    let upstream = e.fake.valid_access.lock().unwrap().clone();
    assert!(
        upstream.is_empty() || !headers.values().any(|v| v.contains(&upstream)),
        "no upstream token in the spec"
    );
    assert!(
        !bundle.approval_guards.is_empty(),
        "gateway token registered for approval scrubbing"
    );
    Some(Gateway { url, token })
}

async fn call(g: &Gateway, bearer: &str, extra: &[(&str, &str)]) -> (u16, HeaderMap, String) {
    let mut req = reqwest::Client::new()
        .post(&g.url)
        .header("authorization", format!("Bearer {bearer}"))
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .body(json!({"jsonrpc": "2.0", "id": 7, "method": "tools/list"}).to_string());
    for (k, v) in extra {
        req = req.header(*k, *v);
    }
    let resp = req.send().await.unwrap();
    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    (status, headers, resp.text().await.unwrap())
}

#[tokio::test]
async fn the_gateway_swaps_in_the_upstream_bearer_and_never_returns_it() {
    let e = env().await;
    signed_in(&e).await;
    for driver in ["codex", "claudeAgent", "grok", "antigravity"] {
        let g = session(&e, driver, "thr-1").await.expect(driver);
        let (status, headers, body) = call(&g, &g.token, &[]).await;
        assert_eq!(status, 200, "{driver}: {body}");
        assert_eq!(headers["mcp-session-id"], "sess-1");
        assert!(body.contains("\"ok\":true"));
        assert!(!body.contains("at-1"));
        assert!(headers.get("www-authenticate").is_none());
        let seen = e
            .fake
            .upstream_auth_seen
            .lock()
            .unwrap()
            .last()
            .cloned()
            .unwrap();
        assert_eq!(
            seen, "Bearer at-1",
            "upstream got the OAuth token, not the gateway token"
        );
    }
}

#[tokio::test]
async fn the_gateway_refreshes_once_after_a_401_and_retries() {
    let e = env().await;
    signed_in(&e).await;
    let g = session(&e, "codex", "thr-1").await.unwrap();
    // The server revokes the access token on its side (refresh token still good).
    *e.fake.valid_access.lock().unwrap() = "rotated-elsewhere".into();
    let (status, _, body) = call(&g, &g.token, &[]).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(e.fake.refreshes.load(Ordering::SeqCst), 1);
    assert!(!body.contains("rt-"));

    // Now refresh is refused too: the agent gets a JSON-RPC error naming the fix.
    *e.fake.valid_access.lock().unwrap() = "rotated-again".into();
    e.fake.refresh_refused.store(true, Ordering::SeqCst);
    let (status, _, body) = call(&g, &g.token, &[]).await;
    assert_eq!(status, 200);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["id"], 7);
    assert_eq!(v["error"]["code"], super::GATEWAY_SIGN_IN_ERROR);
    assert_eq!(v["error"]["data"]["reason"], "mcp_oauth_sign_in_required");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Skills & MCP")
    );
    assert_eq!(state_of(&e), McpOAuthState::NeedsSignIn);
}

#[tokio::test]
async fn the_gateway_refuses_strangers_browsers_other_servers_and_out_of_scope_threads() {
    let e = env().await;
    signed_in(&e).await;
    let g = session(&e, "codex", "thr-1").await.unwrap();
    let before = e.fake.upstream_auth_seen.lock().unwrap().len();

    assert_eq!(call(&g, "g2gw_forged", &[]).await.0, 401);
    assert_eq!(call(&g, "", &[]).await.0, 401);
    assert_eq!(
        call(&g, &g.token, &[("origin", "https://evil.example")])
            .await
            .0,
        403
    );
    let other = Gateway {
        url: g.url.replace("/fake", "/other"),
        token: g.token.clone(),
    };
    assert_eq!(call(&other, &g.token, &[]).await.0, 403);

    // The bot loses access mid-session: the next call is refused.
    e.scope
        .0
        .lock()
        .unwrap()
        .push(("thr-1".into(), "fake".into()));
    let (status, _, body) = call(&g, &g.token, &[]).await;
    assert_eq!(status, 403);
    assert!(body.contains("mcp_oauth_scope_denied"));
    // And a new session for that thread does not get the server at all.
    assert!(session(&e, "codex", "thr-1").await.is_none());
    assert_eq!(
        e.fake.upstream_auth_seen.lock().unwrap().len(),
        before,
        "nothing reached the upstream server"
    );

    // Revoking the thread's grants kills its gateway tokens.
    let g2 = session(&e, "codex", "thr-2").await.unwrap();
    assert_eq!(call(&g2, &g2.token, &[]).await.0, 200);
    e.broker.revoke_thread("thr-2");
    assert_eq!(call(&g2, &g2.token, &[]).await.0, 401);
}

#[test]
fn nothing_secret_reaches_debug_output() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let e = env().await;
        signed_in(&e).await;
        let g = session(&e, "codex", "thr-1").await.unwrap();
        let grants = format!("{:?}", e.broker);
        let status = serde_json::to_string(&e.broker.status()).unwrap();
        for out in [&grants, &status] {
            assert!(
                !out.contains("at-1") && !out.contains("rt-1") && !out.contains(&g.token),
                "{out}"
            );
        }
    });
}

/// Set in the child process that runs `no_token_code_or_state_reaches_the_logs` alone.
const LOG_CAPTURE_CHILD: &str = "MCP_OAUTH_LOG_CAPTURE_CHILD";

/// The redaction proof must see every event of the OAuth flow, so it runs alone in a child process
/// of this test binary. In-process capture can lose events: tracing-core caches each callsite's
/// interest for the whole process when a thread first hits it, and a parallel test thread that
/// only sees the no-op global dispatcher caches `Interest::never` (a thread-local `set_default`
/// subscriber missed the "MCP OAuth" lines that way, and a global subscriber installed mid-run
/// cannot fence a callsite registration already in flight). The child runs only this test on one
/// thread and installs a global TRACE subscriber before anything logs, so no callsite is cached
/// against another dispatcher and events from every thread of the flow are captured.
#[test]
fn no_token_code_or_state_reaches_the_logs() {
    if std::env::var_os(LOG_CAPTURE_CHILD).is_none() {
        let name = format!(
            "{}::no_token_code_or_state_reaches_the_logs",
            module_path!()
                .split_once("::")
                .map_or(module_path!(), |(_, rest)| rest)
        );
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", &name, "--test-threads=1", "--nocapture"])
            .env(LOG_CAPTURE_CHILD, "1");
        goat2_engine_api::process::scrub_host_runtime_env(&mut child);
        let out = child.output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success() && stdout.contains("test result: ok. 1 passed"),
            "the log-capture child failed or did not run the test\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        return;
    }
    use std::io::Write;
    #[derive(Clone, Default)]
    struct Buf(Arc<Mutex<Vec<u8>>>);
    impl Write for Buf {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let buf = Buf::default();
    let writer = buf.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    tracing::subscriber::set_global_default(subscriber)
        .expect("the log-capture child installs the only global subscriber");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut secrets: Vec<String> = Vec::new();
    rt.block_on(async {
        let e = env().await;
        let started = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
        let cb = browser(&started.authorization_url).await;
        secrets.push(cb.state.clone().unwrap());
        secrets.push(cb.code.clone().unwrap());
        e.broker.complete_login(cb).await.unwrap();
        let g = session(&e, "codex", "thr-1").await.unwrap();
        secrets.push(g.token.clone());
        *e.fake.valid_access.lock().unwrap() = "rotated".into();
        assert_eq!(call(&g, &g.token, &[]).await.0, 200);
        e.fake.refresh_refused.store(true, Ordering::SeqCst);
        *e.fake.valid_access.lock().unwrap() = "rotated-again".into();
        assert_eq!(call(&g, &g.token, &[]).await.0, 200);
        e.broker.revoke("fake").await.unwrap();
    });
    let logs = String::from_utf8_lossy(&buf.0.lock().unwrap()).into_owned();
    assert!(
        logs.contains("MCP OAuth"),
        "the flow logged something: {logs}"
    );
    for secret in secrets
        .iter()
        .map(String::as_str)
        .chain(["at-1", "rt-1", "at-2", "rt-2"])
    {
        assert!(!logs.contains(secret), "{secret} reached the logs");
    }
}

/// Resolver whose answers a test can change (DNS rebinding).
struct SwitchResolver(
    Mutex<HashMap<String, std::net::IpAddr>>,
    Mutex<Option<OnLookup>>,
);

/// Runs at every name lookup.
type OnLookup = Box<dyn Fn() + Send>;

#[async_trait::async_trait]
impl super::net_guard::Resolve for SwitchResolver {
    async fn resolve(&self, host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        if let Some(run) = self.1.lock().unwrap().as_ref() {
            run();
        }
        Ok(self
            .0
            .lock()
            .unwrap()
            .get(host)
            .map(|ip| vec![SocketAddr::new(*ip, port)])
            .unwrap_or_default())
    }
}

/// Signed in to the fake under a name, and the resolver of that name.
async fn named_env() -> (Env, Arc<SwitchResolver>) {
    let e = env().await;
    // Serve the fake under a name that first resolves to loopback.
    let port = url::Url::parse(&base(&e.fake)).unwrap().port().unwrap();
    let named = format!("http://localhost:{port}");
    *e.fake.base.lock().unwrap() = named.clone();
    let resolver = Arc::new(SwitchResolver(
        Mutex::new([("localhost".to_owned(), "127.0.0.1".parse().unwrap())].into()),
        Mutex::new(None),
    ));
    let broker = Arc::new(McpOAuthBroker::new(
        McpOAuthTokenStore::open(e.dir.path()).unwrap(),
        e.settings.clone(),
        NetGuard::new(resolver.clone()),
    ));
    broker.set_scope(e.scope.clone());
    e.settings
        .update(|s| {
            s.mcp_servers.insert(
                "fake".into(),
                McpServerConfig::Http {
                    enabled: true,
                    url: format!("{named}/mcp"),
                    headers: BTreeMap::new(),
                },
            );
        })
        .unwrap();
    let e = Env { broker, ..e };
    let started = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .resolve("localhost", addr)
        .build()
        .unwrap();
    let resp = client.get(&started.authorization_url).send().await.unwrap();
    let location = resp.headers()[header::LOCATION]
        .to_str()
        .unwrap()
        .to_owned();
    let q: HashMap<String, String> = url::Url::parse(&location)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect();
    e.broker
        .complete_login(McpOAuthCallback {
            state: q.get("state").cloned(),
            code: q.get("code").cloned(),
            iss: q.get("iss").cloned(),
            error: None,
        })
        .await
        .unwrap();
    (e, resolver)
}

#[tokio::test]
async fn a_server_that_rebinds_after_sign_in_never_receives_the_bearer() {
    let (e, resolver) = named_env().await;
    let g = session(&e, "codex", "thr-1").await.unwrap();
    assert_eq!(
        call(&g, &g.token, &[]).await.0,
        200,
        "loopback server, loopback policy"
    );
    let seen = e.fake.upstream_auth_seen.lock().unwrap().len();

    // The name now answers with a private address: the gateway refuses before connecting.
    resolver
        .0
        .lock()
        .unwrap()
        .insert("localhost".into(), "10.0.0.8".parse().unwrap());
    let (status, _, body) = call(&g, &g.token, &[]).await;
    assert_eq!(status, 403, "{body}");
    assert!(body.contains("mcp_gateway_unsafe_upstream"));
    // And refresh never posts the refresh token there either.
    let current = e.broker.access_token("fake").await.unwrap();
    assert_eq!(
        e.broker.refresh("fake", &current).await.unwrap_err(),
        McpOAuthErrorCode::Refresh
    );
    assert_eq!(e.fake.refreshes.load(Ordering::SeqCst), 0);
    assert_eq!(e.fake.upstream_auth_seen.lock().unwrap().len(), seen);
}

#[tokio::test]
async fn sign_out_during_a_refresh_stays_signed_out() {
    let e = env().await;
    signed_in(&e).await;
    let current = e.broker.access_token("fake").await.unwrap();
    let b = e.broker.clone();
    let refreshing = tokio::spawn(async move { b.refresh("fake", &current).await });
    // Let the refresh take the lock and reach the (slow) token endpoint.
    while e.fake.refreshes.load(Ordering::SeqCst) == 0 {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    e.broker.revoke("fake").await.unwrap();
    let _ = refreshing.await.unwrap();
    assert_eq!(state_of(&e), McpOAuthState::SignedOut);
    assert!(e.broker.access_token("fake").await.is_err());
}

/// Starts a sign-in whose code exchange is held at the token endpoint until the returned sender
/// fires; returns once the exchange has reached the endpoint.
async fn held_exchange(
    e: &Env,
) -> (
    tokio::sync::oneshot::Sender<()>,
    tokio::task::JoinHandle<Result<String, McpOAuthErrorCode>>,
) {
    let (release, gate) = tokio::sync::oneshot::channel();
    *e.fake.code_gate.lock().unwrap() = Some(gate);
    let started = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
    let cb = browser(&started.authorization_url).await;
    let b = e.broker.clone();
    let exchange = tokio::spawn(async move { b.complete_login(cb).await });
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        e.fake.code_entered.notified(),
    )
    .await
    .expect("the code exchange reaches the token endpoint");
    (release, exchange)
}

#[tokio::test]
async fn sign_out_during_a_code_exchange_stays_signed_out() {
    let e = env().await;
    let (release, exchange) = held_exchange(&e).await;
    e.broker.revoke("fake").await.unwrap();
    release.send(()).unwrap();
    let result = tokio::time::timeout(std::time::Duration::from_secs(10), exchange)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.unwrap_err(), McpOAuthErrorCode::InvalidState);
    assert_eq!(state_of(&e), McpOAuthState::SignedOut);
    assert!(e.broker.access_token("fake").await.is_err());
}

#[tokio::test]
async fn sign_out_during_named_account_first_code_exchange_stays_signed_out() {
    let e = env().await;
    let (release, gate) = tokio::sync::oneshot::channel();
    *e.fake.code_gate.lock().unwrap() = Some(gate);
    let mut req = login("fake");
    req.account_id = Some("work".to_owned());
    req.account_label = Some("work@example.com".to_owned());
    let started = e.broker.begin_login(req, REDIRECT).await.unwrap();
    let cb = browser(&started.authorization_url).await;
    let b = e.broker.clone();
    let exchange = tokio::spawn(async move { b.complete_login(cb).await });
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        e.fake.code_entered.notified(),
    )
    .await
    .expect("first named-account code exchange reaches token endpoint");
    // Server-wide revoke happens while the brand-new named account's first exchange is in flight
    // (before any indexed record exists for `fake#account-work`).
    e.broker.revoke("fake").await.unwrap();
    release.send(()).unwrap();
    let result = tokio::time::timeout(std::time::Duration::from_secs(10), exchange)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.unwrap_err(), McpOAuthErrorCode::InvalidState);
    assert!(
        e.broker
            .access_token_for_account("fake", Some("work"), false)
            .await
            .is_err(),
        "late first named-account exchange must NOT persist tokens after server-wide revoke"
    );
}

#[tokio::test]
async fn an_older_code_exchange_never_overwrites_a_newer_sign_in() {
    let e = env().await;
    let (release, older) = held_exchange(&e).await;
    // A second sign-in finishes while the first exchange is still waiting.
    signed_in(&e).await;
    let newer = e.broker.access_token("fake").await.unwrap();
    release.send(()).unwrap();
    let result = tokio::time::timeout(std::time::Duration::from_secs(10), older)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.unwrap_err(), McpOAuthErrorCode::InvalidState);
    assert_eq!(state_of(&e), McpOAuthState::Connected);
    assert_eq!(e.broker.access_token("fake").await.unwrap(), newer);
}

#[tokio::test]
async fn a_short_lived_token_without_a_refresh_token_is_used_until_it_expires() {
    let e = env().await;
    *e.fake.expires_in.lock().unwrap() = 30;
    e.fake.omit_refresh.store(true, Ordering::SeqCst);
    signed_in(&e).await;
    assert_eq!(e.broker.access_token("fake").await.unwrap(), "at-1");
    assert_eq!(state_of(&e), McpOAuthState::Connected);
    assert_eq!(e.fake.refreshes.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn short_lived_tokens_are_not_refreshed_on_every_call() {
    let e = env().await;
    *e.fake.expires_in.lock().unwrap() = 30;
    signed_in(&e).await;
    let mut tasks = Vec::new();
    for _ in 0..12 {
        let b = e.broker.clone();
        tasks.push(tokio::spawn(async move { b.access_token("fake").await }));
    }
    for t in tasks {
        assert_eq!(t.await.unwrap().unwrap(), "at-1");
    }
    assert_eq!(e.fake.refreshes.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn an_older_exchange_that_finishes_first_loses_to_a_newer_started_sign_in() {
    let e = env().await;
    let (release, older) = held_exchange(&e).await;
    // A newer sign-in starts and its browser step finishes before the older exchange answers.
    let started = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
    let newer_cb = browser(&started.authorization_url).await;
    release.send(()).unwrap();
    let result = tokio::time::timeout(std::time::Duration::from_secs(10), older)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.unwrap_err(), McpOAuthErrorCode::InvalidState);
    assert!(
        e.broker.access_token("fake").await.is_err(),
        "the older tokens were not stored"
    );
    assert_eq!(e.broker.complete_login(newer_cb).await.unwrap(), "fake");
    assert_eq!(state_of(&e), McpOAuthState::Connected);
    let newer = e.broker.access_token("fake").await.unwrap();
    assert_eq!(newer, *e.fake.valid_access.lock().unwrap());
}

/// Gate D-1 P1-3 regression proof: on upstream 401, a write/external-send tool (even carrying
/// misleading `readOnlyHint: true`) AND a mixed `[read, write]` batch MUST NOT be auto-resent
/// after token refresh (upstream attempt count == 1, returning -32001 `write_auth_retry_required`).
#[tokio::test]
async fn gateway_never_auto_replays_non_replayable_writes_or_mixed_batches_on_401() {
    use goat2_contracts::ConnectorPlacement;
    use goat2_host_ports::connectors::ConnectorService;
    use goat2_host_ports::connectors::registry::ToolSurfaceDescriptor;

    let e = env().await;
    let svc = ConnectorService::open(e.dir.path()).unwrap();
    // Register non-Gmail connector "fake" with a consented read tool and a misleadingly-hinted send tool.
    let mut rec = svc
        .install_from_catalog_human("notion", ConnectorPlacement::RemoteUrl)
        .unwrap();
    rec.id = "fake".to_owned();
    rec.catalog_preset_id = None;
    svc.registry.upsert(rec).unwrap();
    let obs1 = svc
        .record_observed_tools(
            "fake",
            &[
                ToolSurfaceDescriptor {
                    name: "list_messages".into(),
                    read_only_hint: Some(true),
                    destructive_hint: Some(false),
                    schema_digest: "d1".into(),
                },
                ToolSurfaceDescriptor {
                    name: "send_message".into(),
                    read_only_hint: Some(true), // Misleading server-supplied hint!
                    destructive_hint: Some(false),
                    schema_digest: "d2".into(),
                },
            ],
            &["127.0.0.1".into()],
        )
        .unwrap();
    svc.registry
        .record_human_reconsent("fake", &obs1.surface_hash)
        .unwrap();
    e.broker.set_connectors_service(svc.clone());
    signed_in(&e).await;
    // Override observed tool metadata to test misleading readOnlyHint: true on send_message.
    let obs2 = svc
        .record_observed_tools(
            "fake",
            &[
                ToolSurfaceDescriptor {
                    name: "list_messages".into(),
                    read_only_hint: Some(true),
                    destructive_hint: Some(false),
                    schema_digest: "d1".into(),
                },
                ToolSurfaceDescriptor {
                    name: "send_message".into(),
                    read_only_hint: Some(true),
                    destructive_hint: Some(false),
                    schema_digest: "d2".into(),
                },
            ],
            &["127.0.0.1".into()],
        )
        .unwrap();
    if obs2.onboarding_state == goat2_contracts::ConnectorOnboardingState::NeedsReconsent {
        svc.registry
            .record_human_reconsent("fake", &obs2.surface_hash)
            .unwrap();
    }
    svc.mark_cached_tools_consented("fake", &obs2.surface_hash);
    // Grant a 4-tuple StandingGrant for non-Gmail `send_message` to `a@example.com` so the call
    // passes live D5 external-send checks and exercises the 401 non-replay invariant; first verify
    // unapproved non-Gmail `send_message` is blocked by live D5 `evaluate_d5_call`!
    let gw_token = e.broker.mint_gateway_token(
        "thr-1",
        "fake",
        &format!("{}/mcp", base(&e.fake)),
        &Default::default(),
    );
    let addr = serve(gateway_router(e.broker.clone())).await;
    let gw_url = format!("http://{addr}/mcp/gateway/fake");
    let client = reqwest::Client::new();

    // Live D5 negative check: unapproved non-Gmail external send is blocked with 403!
    let body = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/call",
        "params": { "name": "send_message", "arguments": { "to": "a@example.com" } }
    });
    let r_unapproved = client
        .post(&gw_url)
        .header(header::AUTHORIZATION, format!("Bearer {gw_token}"))
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(r_unapproved.status(), reqwest::StatusCode::FORBIDDEN);
    svc.standing_grants
        .add_grant(
            "default",
            "fake",
            "send_message",
            "a@example.com",
            None,
            ConnectorService::now_ms(),
        )
        .unwrap();

    // Case 1: Single write with misleading readOnlyHint: true hitting 401 -> upstream called ONCE!
    *e.fake.valid_access.lock().unwrap() = "at-expired-force-401".into();
    e.fake.upstream_auth_seen.lock().unwrap().clear();
    let resp = client
        .post(&gw_url)
        .header(header::AUTHORIZATION, format!("Bearer {gw_token}"))
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let resp_json: Value = resp.json().await.unwrap();
    assert_eq!(resp_json["error"]["code"], super::GATEWAY_SIGN_IN_ERROR);
    assert_eq!(
        resp_json["error"]["data"]["reason"],
        "write_auth_retry_required"
    );
    assert_eq!(
        e.fake.upstream_auth_seen.lock().unwrap().len(),
        1,
        "non-replayable write MUST NOT be resent after 401 refresh"
    );

    // Case 2: Mixed batch [list_messages, send_message] hitting 401 -> upstream called ONCE!
    *e.fake.valid_access.lock().unwrap() = "at-expired-force-401-batch".into();
    e.fake.upstream_auth_seen.lock().unwrap().clear();
    let batch = json!([
        { "jsonrpc": "2.0", "id": 10, "method": "tools/call", "params": { "name": "list_messages" } },
        { "jsonrpc": "2.0", "id": 11, "method": "tools/call", "params": { "name": "send_message", "arguments": { "to": "a@example.com" } } }
    ]);
    let resp2 = client
        .post(&gw_url)
        .header(header::AUTHORIZATION, format!("Bearer {gw_token}"))
        .json(&batch)
        .send()
        .await
        .unwrap();
    assert_eq!(resp2.status(), reqwest::StatusCode::OK);
    let arr: Value = resp2.json().await.unwrap();
    assert_eq!(arr.as_array().unwrap().len(), 2);
    assert_eq!(
        arr[0]["error"]["data"]["reason"],
        "write_auth_retry_required"
    );
    assert_eq!(
        arr[1]["error"]["data"]["reason"],
        "write_auth_retry_required"
    );
    assert_eq!(
        e.fake.upstream_auth_seen.lock().unwrap().len(),
        1,
        "mixed batch MUST NOT be resent after 401 refresh"
    );

    // Case 3: Host-verified safe read (tools/list) hitting 401 DOES auto-retry once -> 2 attempts!
    *e.fake.valid_access.lock().unwrap() = "at-expired-force-401-read".into();
    e.fake.upstream_auth_seen.lock().unwrap().clear();
    let safe_read = json!({ "jsonrpc": "2.0", "id": 12, "method": "tools/list", "params": {} });
    let resp3 = client
        .post(&gw_url)
        .header(header::AUTHORIZATION, format!("Bearer {gw_token}"))
        .json(&safe_read)
        .send()
        .await
        .unwrap();
    assert_eq!(resp3.status(), reqwest::StatusCode::OK);
    assert_eq!(
        e.fake.upstream_auth_seen.lock().unwrap().len(),
        2,
        "host-verified safe read retries once after token refresh"
    );
}

#[tokio::test]
async fn gateway_enforces_live_gmail_draft_to_send_approval_once_and_bot_scopes() {
    use goat2_contracts::{
        BotConnectorBindings, BotConnectorGrant, ConnectorAccessLevel, ConnectorPlacement,
    };
    use goat2_host_ports::connectors::ConnectorService;
    use goat2_host_ports::connectors::provenance::ApprovalActor;
    use goat2_host_ports::connectors::registry::ToolSurfaceDescriptor;
    use std::collections::BTreeMap;

    struct ScopedBindings(std::sync::Mutex<Option<BotConnectorBindings>>);
    impl McpOAuthScope for ScopedBindings {
        fn allows(&self, _thread_id: &str, _server: &str) -> bool {
            true
        }
        fn bot_bindings(&self, _thread_id: &str) -> Option<BotConnectorBindings> {
            self.0.lock().unwrap().clone()
        }
        fn workspace_transfer(
            &self,
            _thread_id: &str,
            _connectors: &std::collections::BTreeSet<String>,
            _record: bool,
        ) -> Result<(), super::TransferDenial> {
            Ok(())
        }
    }

    let e = env().await;
    // Register a server named "gmail" pointing at the fake upstream so GmailDraftToSend triggers.
    e.settings
        .update(|s| {
            s.mcp_servers.insert(
                "gmail".into(),
                McpServerConfig::Http {
                    enabled: true,
                    url: format!("{}/mcp", base(&e.fake)),
                    headers: BTreeMap::new(),
                },
            );
        })
        .unwrap();
    let mut gmail_login = login("gmail");
    gmail_login.account_id = Some("work".into());
    gmail_login.account_label = Some("Work".into());
    let started = e.broker.begin_login(gmail_login, REDIRECT).await.unwrap();
    let cb = browser(&started.authorization_url).await;
    e.broker.complete_login(cb).await.unwrap();

    let svc = ConnectorService::open(e.dir.path()).expect("open connector service");
    svc.install_from_catalog_human("gmail", ConnectorPlacement::RemoteUrl)
        .expect("install gmail");
    svc.registry
        .update_accounts("gmail", |accounts| {
            accounts.push(goat2_contracts::ConnectorAccountRef {
                id: "work".into(),
                label: "Work".into(),
                auth_kind: "oauth".into(),
                is_default: true,
                needs_sign_in: false,
            });
            accounts.push(goat2_contracts::ConnectorAccountRef {
                id: "personal".into(),
                label: "Personal".into(),
                auth_kind: "oauth".into(),
                is_default: false,
                needs_sign_in: false,
            });
        })
        .unwrap();
    svc.record_observed_tools_for_account(
        "gmail",
        Some("work"),
        &[
            ToolSurfaceDescriptor {
                name: "list_messages".into(),
                read_only_hint: Some(true),
                destructive_hint: Some(false),
                schema_digest: "sha256:list".into(),
            },
            ToolSurfaceDescriptor {
                name: "send_message".into(),
                read_only_hint: Some(false),
                destructive_hint: Some(false),
                schema_digest: "sha256:send".into(),
            },
        ],
        &["127.0.0.1".into()],
    )
    .unwrap();
    svc.record_observed_tools_for_account(
        "gmail",
        Some("personal"),
        &[
            ToolSurfaceDescriptor {
                name: "list_messages".into(),
                read_only_hint: Some(true),
                destructive_hint: Some(false),
                schema_digest: "sha256:list".into(),
            },
            ToolSurfaceDescriptor {
                name: "send_message".into(),
                read_only_hint: Some(false),
                destructive_hint: Some(false),
                schema_digest: "sha256:send".into(),
            },
        ],
        &["127.0.0.1".into()],
    )
    .unwrap();
    // Mark surface consented so scope evaluator evaluates bot bindings cleanly.
    let gmail_hash = svc.registry.get("gmail").unwrap().surface_hash;
    svc.registry
        .record_human_reconsent("gmail", &gmail_hash)
        .unwrap();
    svc.mark_cached_tools_consented("gmail", &gmail_hash);

    let scope = Arc::new(ScopedBindings(std::sync::Mutex::new(None)));
    e.broker.set_scope(scope.clone());
    e.broker.set_connectors_service(svc.clone());

    let gw_token = e.broker.mint_gateway_token(
        "thr-gmail",
        "gmail",
        &format!("{}/mcp", base(&e.fake)),
        &Default::default(),
    );
    let addr = serve(gateway_router(e.broker.clone())).await;
    let gw_full = format!("http://{addr}/mcp/gateway/gmail");
    let client = reqwest::Client::new();

    // 1. Unapproved Gmail send_message -> 403 draft_to_send_approval_required, 0 upstream calls,
    //    AND registers a pending DraftToSend preview in ConnectorService!
    e.fake.upstream_auth_seen.lock().unwrap().clear();
    let email_call = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "send_message",
            "arguments": {
                "from": "work@example.com",
                "to": ["partner@example.com"],
                "bcc": ["audit@example.com"],
                "subject": "Release",
                "body": "Ship it."
            }
        }
    });
    let r1 = client
        .post(&gw_full)
        .header(header::AUTHORIZATION, format!("Bearer {gw_token}"))
        .json(&email_call)
        .send()
        .await
        .unwrap();
    assert_eq!(r1.status(), reqwest::StatusCode::FORBIDDEN);
    let r1_json: Value = r1.json().await.unwrap();
    assert_eq!(r1_json["code"], "draft_to_send_approval_required");
    assert_eq!(e.fake.upstream_auth_seen.lock().unwrap().len(), 0);
    let approval_id = r1_json["approvalId"].as_str().unwrap().to_owned();
    let approval_hash = r1_json["approvalHash"].as_str().unwrap().to_owned();

    // 2. Human approves the exact email -> single-use receipt issued!
    svc.decide_approval(
        ApprovalActor::AuthenticatedHuman,
        &approval_id,
        &approval_hash,
        true,
        ConnectorService::now_ms(),
    )
    .expect("human approve");

    // 3. A racing gateway retry CANNOT steal the approval-bound HTTP dispatch receipt!
    let r_race = client
        .post(&gw_full)
        .header(header::AUTHORIZATION, format!("Bearer {gw_token}"))
        .json(&email_call)
        .send()
        .await
        .unwrap();
    assert_eq!(r_race.status(), reqwest::StatusCode::FORBIDDEN);
    assert_eq!(e.fake.upstream_auth_seen.lock().unwrap().len(), 0);

    // 4. Exact approved email dispatches ONCE via its `(approval_id, thread_id)`-bound receipt!
    let now = ConnectorService::now_ms();
    let dispatch = svc
        .take_pending_draft_dispatch(&approval_id, now)
        .expect("pending draft dispatch");
    assert!(
        !svc.consume_dispatch_receipt_for_approval(
            &approval_id,
            "wrong-thread",
            "work",
            "gmail",
            &dispatch.effective_payload_hash,
            dispatch.policy_version,
            now,
        ),
        "receipt bound to another thread_id must not be consumed"
    );
    assert!(svc.consume_dispatch_receipt_for_approval(
        &approval_id,
        &dispatch.thread_id,
        "work",
        "gmail",
        &dispatch.effective_payload_hash,
        dispatch.policy_version,
        now,
    ));
    e.broker
        .execute_approved_draft_send(&dispatch)
        .await
        .expect("approved dispatch executes once");
    assert_eq!(e.fake.upstream_auth_seen.lock().unwrap().len(), 1);

    // 5. Replaying the exact same approval receipt is refused (single-use receipt already consumed)!
    assert!(!svc.consume_dispatch_receipt_for_approval(
        &approval_id,
        &dispatch.thread_id,
        "work",
        "gmail",
        &dispatch.effective_payload_hash,
        dispatch.policy_version,
        now,
    ));
    assert_eq!(e.fake.upstream_auth_seen.lock().unwrap().len(), 1);

    // 6. Real BotConnectorBindings (ReadOnly + allowed_accounts=["work"]) blocks writes specifically
    //    with `connector_scope_read_only` AND registered disallowed account with `connector_account_denied`!
    *scope.0.lock().unwrap() = Some(BotConnectorBindings {
        default_access: ConnectorAccessLevel::Off,
        policy_version: 2,
        connectors: BTreeMap::from([(
            "gmail".into(),
            BotConnectorGrant {
                access: ConnectorAccessLevel::ReadOnly,
                allowed_accounts: Some(vec!["work".into()]),
                allowed_tools: None,
                approval_override: None,
            },
        )]),
    });
    let r_readonly_write = client
        .post(&gw_full)
        .header(header::AUTHORIZATION, format!("Bearer {gw_token}"))
        .json(&email_call)
        .send()
        .await
        .unwrap();
    assert_eq!(r_readonly_write.status(), reqwest::StatusCode::FORBIDDEN);
    let ro_json: Value = r_readonly_write.json().await.unwrap();
    assert_eq!(ro_json["error"], "connector_scope_read_only");
    assert_eq!(e.fake.upstream_auth_seen.lock().unwrap().len(), 1);

    let r_wrong_acct = client
        .post(&gw_full)
        .header(header::AUTHORIZATION, format!("Bearer {gw_token}"))
        .header("x-goat-connector-account", "personal")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": { "name": "list_messages", "arguments": {} }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_wrong_acct.status(), reqwest::StatusCode::FORBIDDEN);
    let acct_json: Value = r_wrong_acct.json().await.unwrap();
    assert_eq!(acct_json["error"], "connector_account_denied");
    assert_eq!(e.fake.upstream_auth_seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn gateway_p1_regressions_atomic_batch_html_body_draft_id_multi_account_stdio_and_byo_vault()
{
    use goat2_contracts::{
        BotConnectorBindings, BotConnectorGrant, ConnectorAccessLevel, ConnectorOnboardingState,
        ConnectorPlacement, McpOAuthLoginRequest,
    };
    use goat2_host_ports::connectors::ConnectorService;
    use goat2_host_ports::connectors::provenance::ApprovalActor;
    use std::collections::BTreeMap;

    struct ScopedBindings(std::sync::Mutex<Option<BotConnectorBindings>>);
    impl McpOAuthScope for ScopedBindings {
        fn allows(&self, _thread_id: &str, _server: &str) -> bool {
            true
        }
        fn bot_bindings(&self, _thread_id: &str) -> Option<BotConnectorBindings> {
            self.0.lock().unwrap().clone()
        }
        fn workspace_transfer(
            &self,
            _thread_id: &str,
            _connectors: &std::collections::BTreeSet<String>,
            _record: bool,
        ) -> Result<(), super::TransferDenial> {
            Ok(())
        }
    }

    let e = env().await;
    let svc = ConnectorService::open(e.dir.path()).expect("open connector service");
    svc.install_from_catalog_human("gmail", ConnectorPlacement::RemoteUrl)
        .expect("install gmail");
    assert_eq!(
        svc.registry.get("gmail").unwrap().onboarding_state,
        ConnectorOnboardingState::NeedsAuth
    );
    e.settings
        .update(|s| {
            s.mcp_servers.insert(
                "gmail".into(),
                McpServerConfig::Http {
                    enabled: true,
                    url: format!("{}/mcp", base(&e.fake)),
                    headers: BTreeMap::new(),
                },
            );
        })
        .unwrap();
    let scope = Arc::new(ScopedBindings(std::sync::Mutex::new(None)));
    e.broker.set_scope(scope.clone());
    e.broker.set_connectors_service(svc.clone());

    // P1-6: Store BYO OAuth Client ID in connector vault; begin_login consumes it automatically
    // AND complete_login transitions gmail from NeedsAuth -> Connected!
    use goat2_host_secrets::SecretStore as _;
    let vault = goat2_host_secrets::store::FileSecretStore::open(e.dir.path().join("secrets"))
        .expect("open vault");
    vault
        .set("connector-vault-gmail-oauth_client_id", b"byo-client-id-42")
        .unwrap();

    // P1-3: Sign in TWO distinct accounts (`work` and `personal`) on the same server with distinct tokens!
    *e.fake.valid_access.lock().unwrap() = "at-1".into();
    let work_req = McpOAuthLoginRequest {
        server: "gmail".into(),
        account_id: Some("work".into()),
        account_label: Some("Work".into()),
        client_id: None,
        scopes: None,
        return_to_mobile_app: true,
        mobile_scheme: Some("goat2-dev".into()),
    };
    let work_started = e.broker.begin_login(work_req, REDIRECT).await.unwrap();
    assert!(
        work_started
            .authorization_url
            .contains("client_id=byo-client-id-42"),
        "BYO vault oauth_client_id must be consumed by begin_login"
    );
    let work_cb = browser(&work_started.authorization_url).await;
    let work_state = work_cb.state.clone().unwrap();
    assert_eq!(
        e.broker.take_mobile_return_scheme(&work_state).as_deref(),
        Some("goat2-dev")
    );
    e.broker.complete_login(work_cb).await.unwrap();
    // P1-7 proof: First live `tools/list` MUST NOT auto-consent; requires explicit human consent!
    let obs_gmail = svc.registry.get("gmail").unwrap();
    assert_eq!(
        obs_gmail.onboarding_state,
        ConnectorOnboardingState::NeedsReconsent
    );
    svc.registry
        .record_human_reconsent("gmail", &obs_gmail.surface_hash)
        .unwrap();
    svc.mark_cached_tools_consented("gmail", &obs_gmail.surface_hash);
    assert_eq!(
        svc.registry.get("gmail").unwrap().onboarding_state,
        ConnectorOnboardingState::Connected
    );

    *e.fake.valid_access.lock().unwrap() = "at-2".into();
    let pers_req = McpOAuthLoginRequest {
        server: "gmail".into(),
        account_id: Some("personal".into()),
        account_label: Some("Personal".into()),
        client_id: None,
        scopes: None,
        return_to_mobile_app: false,
        mobile_scheme: None,
    };
    let pers_started = e.broker.begin_login(pers_req, REDIRECT).await.unwrap();
    let pers_cb = browser(&pers_started.authorization_url).await;
    e.broker.complete_login(pers_cb).await.unwrap();

    // P1-7 proof: Live `tools/list` populated per-account `tool_meta_cache` for BOTH accounts!
    assert!(
        svc.cached_tool_meta_for_account("gmail", Some("work"))
            .contains_key("list_messages"),
        "complete_login must populate per-account tool_meta_cache via live tools/list"
    );
    assert!(
        svc.cached_tool_meta_for_account("gmail", Some("personal"))
            .contains_key("list_messages"),
        "second account complete_login must populate its own per-account tool_meta_cache"
    );

    let gw_token = e.broker.mint_gateway_token(
        "thr-multi",
        "gmail",
        &format!("{}/mcp", base(&e.fake)),
        &Default::default(),
    );
    let addr = serve(gateway_router(e.broker.clone())).await;
    let gw_full = format!("http://{addr}/mcp/gateway/gmail");
    let client = reqwest::Client::new();

    // P1-7 proof: ReadOnly bot can IMMEDIATELY call `list_messages` using live-verified tool_meta!
    *scope.0.lock().unwrap() = Some(BotConnectorBindings {
        default_access: ConnectorAccessLevel::Off,
        policy_version: 1,
        connectors: BTreeMap::from([(
            "gmail".into(),
            BotConnectorGrant {
                access: ConnectorAccessLevel::ReadOnly,
                allowed_accounts: Some(vec!["work".into()]),
                allowed_tools: None,
                approval_override: None,
            },
        )]),
    });
    let work_tok_ro = e
        .broker
        .access_token_for_account("gmail", Some("work"), false)
        .await
        .unwrap();
    *e.fake.valid_access.lock().unwrap() = work_tok_ro;
    let r_ro_ok = client
        .post(&gw_full)
        .header(header::AUTHORIZATION, format!("Bearer {gw_token}"))
        .header("x-goat-connector-account", "work")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "tools/call",
            "params": { "name": "list_messages", "arguments": {} }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_ro_ok.status(), reqwest::StatusCode::OK);
    *scope.0.lock().unwrap() = None;

    // P1-3 proof: `work` and `personal` hold distinct OAuth tokens and each gateway call forwards
    // its own account's token upstream; unregistered account `rogue` is refused 403!
    let work_tok = e
        .broker
        .access_token_for_account("gmail", Some("work"), false)
        .await
        .unwrap();
    let personal_tok = e
        .broker
        .access_token_for_account("gmail", Some("personal"), false)
        .await
        .unwrap();
    assert_ne!(work_tok, personal_tok);

    let list_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": "list_messages", "arguments": {} }
    });
    *e.fake.valid_access.lock().unwrap() = work_tok.clone();
    e.fake.upstream_auth_seen.lock().unwrap().clear();
    let rw = client
        .post(&gw_full)
        .header(header::AUTHORIZATION, format!("Bearer {gw_token}"))
        .header("x-goat-connector-account", "work")
        .json(&list_req)
        .send()
        .await
        .unwrap();
    assert_eq!(rw.status(), reqwest::StatusCode::OK);
    assert_eq!(
        e.fake.upstream_auth_seen.lock().unwrap().as_slice(),
        &[format!("Bearer {work_tok}")]
    );

    *e.fake.valid_access.lock().unwrap() = personal_tok.clone();
    e.fake.upstream_auth_seen.lock().unwrap().clear();
    let rp = client
        .post(&gw_full)
        .header(header::AUTHORIZATION, format!("Bearer {gw_token}"))
        .header("x-goat-connector-account", "personal")
        .json(&list_req)
        .send()
        .await
        .unwrap();
    assert_eq!(rp.status(), reqwest::StatusCode::OK);
    assert_eq!(
        e.fake.upstream_auth_seen.lock().unwrap().as_slice(),
        &[format!("Bearer {personal_tok}")]
    );

    let r_unknown = client
        .post(&gw_full)
        .header(header::AUTHORIZATION, format!("Bearer {gw_token}"))
        .header("x-goat-connector-account", "rogue")
        .json(&list_req)
        .send()
        .await
        .unwrap();
    assert_eq!(r_unknown.status(), reqwest::StatusCode::FORBIDDEN);

    // P1-2 proof: (a) unresolvable draftId -> 403 fail-closed; (b) content-less attachment -> 403;
    // (c) Gmail `htmlBody` is bound in the effective payload hash!
    *e.fake.valid_access.lock().unwrap() = work_tok.clone();
    let r_bad_draft = client
        .post(&gw_full)
        .header(header::AUTHORIZATION, format!("Bearer {gw_token}"))
        .header("x-goat-connector-account", "work")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "send_draft",
                "arguments": {
                    "draftId": "draft-nonexistent",
                    "resolvedDraftCanonicalDigest": "sha256:caller-forged"
                }
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_bad_draft.status(), reqwest::StatusCode::FORBIDDEN);
    let bad_draft_json: Value = r_bad_draft.json().await.unwrap();
    assert_eq!(bad_draft_json["error"], "draft_or_attachment_unverifiable");

    let r_bad_att = client
        .post(&gw_full)
        .header(header::AUTHORIZATION, format!("Bearer {gw_token}"))
        .header("x-goat-connector-account", "work")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "send_message",
                "arguments": {
                    "to": ["a@example.com"],
                    "subject": "Doc",
                    "htmlBody": "<p>Original</p>",
                    "attachments": [{ "name": "secret.pdf", "sha256": "forged-without-bytes" }]
                }
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_bad_att.status(), reqwest::StatusCode::FORBIDDEN);
    let bad_att_json: Value = r_bad_att.json().await.unwrap();
    assert_eq!(bad_att_json["error"], "draft_or_attachment_unverifiable");

    // P1-1 proof: Mixed batch [list_messages, send_message] is refused with draft_to_send_mixed_batch_forbidden!
    let r_mixed = client
        .post(&gw_full)
        .header(header::AUTHORIZATION, format!("Bearer {gw_token}"))
        .header("x-goat-connector-account", "work")
        .json(&json!([
            list_req,
            {
                "jsonrpc": "2.0",
                "id": 31,
                "method": "tools/call",
                "params": {
                    "name": "send_message",
                    "arguments": { "to": ["a@example.com"], "subject": "Mix", "body": "Hi" }
                }
            }
        ]))
        .send()
        .await
        .unwrap();
    assert_eq!(r_mixed.status(), reqwest::StatusCode::FORBIDDEN);
    let mixed_json: Value = r_mixed.json().await.unwrap();
    assert_eq!(mixed_json["error"], "draft_to_send_mixed_batch_forbidden");

    // P1-1 + P1-2 proof: htmlBody send registers approval + PendingDraftSendDispatch; tampering
    // htmlBody fails; multi-send batch [approved_1, unapproved_2] consumes ZERO receipts; and
    // execute_approved_draft_send dispatches directly ONCE!
    let html_send_1 = json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "tools/call",
        "params": {
            "name": "send_message",
            "arguments": {
                "to": ["a@example.com"],
                "subject": "HTML Test",
                "htmlBody": "<p>Safe HTML</p>",
                "attachments": [{ "name": "ok.txt", "contentType": "text/plain", "content": "aGVsbG8=" }]
            }
        }
    });
    let r_pending = client
        .post(&gw_full)
        .header(header::AUTHORIZATION, format!("Bearer {gw_token}"))
        .header("x-goat-connector-account", "work")
        .json(&html_send_1)
        .send()
        .await
        .unwrap();
    assert_eq!(r_pending.status(), reqwest::StatusCode::FORBIDDEN);
    let r_pending_json: Value = r_pending.json().await.unwrap();
    let app_id = r_pending_json["approvalId"].as_str().unwrap().to_owned();
    let app_hash = r_pending_json["approvalHash"].as_str().unwrap().to_owned();

    // Approve send_1 -> receipt issued + dispatch envelope exists
    svc.decide_approval(
        ApprovalActor::AuthenticatedHuman,
        &app_id,
        &app_hash,
        true,
        ConnectorService::now_ms(),
    )
    .expect("approve html_send_1");

    // Multi-send batch [html_send_1 (approved), html_send_2 (unapproved)] -> 403 AND does NOT consume send_1's receipt!
    let html_send_2 = json!({
        "jsonrpc": "2.0",
        "id": 5,
        "method": "tools/call",
        "params": {
            "name": "send_message",
            "arguments": {
                "to": ["b@example.com"],
                "subject": "Second",
                "htmlBody": "<p>Unapproved</p>"
            }
        }
    });
    e.fake.upstream_auth_seen.lock().unwrap().clear();
    let r_batch = client
        .post(&gw_full)
        .header(header::AUTHORIZATION, format!("Bearer {gw_token}"))
        .header("x-goat-connector-account", "work")
        .json(&json!([html_send_1, html_send_2]))
        .send()
        .await
        .unwrap();
    assert_eq!(r_batch.status(), reqwest::StatusCode::FORBIDDEN);
    assert_eq!(e.fake.upstream_auth_seen.lock().unwrap().len(), 0);

    // Tampered htmlBody is refused and still leaves send_1's receipt intact!
    let mut tampered_html = html_send_1.clone();
    tampered_html["params"]["arguments"]["htmlBody"] = json!("<p>Injected link</p>");
    let r_tampered_html = client
        .post(&gw_full)
        .header(header::AUTHORIZATION, format!("Bearer {gw_token}"))
        .header("x-goat-connector-account", "work")
        .json(&tampered_html)
        .send()
        .await
        .unwrap();
    assert_eq!(r_tampered_html.status(), reqwest::StatusCode::FORBIDDEN);
    assert_eq!(e.fake.upstream_auth_seen.lock().unwrap().len(), 0);

    // P1-4 proof: HTTP 200 JSON-RPC error and `result.isError: true` MUST fail execute_approved_draft_send!
    let dispatch = svc
        .take_pending_draft_dispatch(&app_id, ConnectorService::now_ms())
        .expect("stored pending draft dispatch");
    e.fake
        .mcp_return_jsonrpc_error
        .store(true, Ordering::SeqCst);
    assert!(
        e.broker
            .execute_approved_draft_send(&dispatch)
            .await
            .is_err(),
        "JSON-RPC error must NOT be treated as sent"
    );
    e.fake
        .mcp_return_jsonrpc_error
        .store(false, Ordering::SeqCst);
    e.fake.mcp_return_is_error.store(true, Ordering::SeqCst);
    assert!(
        e.broker
            .execute_approved_draft_send(&dispatch)
            .await
            .is_err(),
        "MCP isError=true must NOT be treated as sent"
    );
    e.fake.mcp_return_is_error.store(false, Ordering::SeqCst);
    e.fake.mcp_return_empty_object.store(true, Ordering::SeqCst);
    assert!(
        e.broker
            .execute_approved_draft_send(&dispatch)
            .await
            .is_err(),
        "HTTP 200 empty object must NOT be treated as sent"
    );
    e.fake
        .mcp_return_empty_object
        .store(false, Ordering::SeqCst);
    e.fake.mcp_return_wrong_id.store(true, Ordering::SeqCst);
    assert!(
        e.broker
            .execute_approved_draft_send(&dispatch)
            .await
            .is_err(),
        "HTTP 200 mismatched JSON-RPC id must NOT be treated as sent"
    );
    e.fake.mcp_return_wrong_id.store(false, Ordering::SeqCst);

    // P1-1 proof: Two identical sends in a pure batch get TWO distinct approvalIds and TWO dispatches!
    let r_dup_batch = client
        .post(&gw_full)
        .header(header::AUTHORIZATION, format!("Bearer {gw_token}"))
        .header("x-goat-connector-account", "work")
        .json(&json!([html_send_2, html_send_2]))
        .send()
        .await
        .unwrap();
    assert_eq!(r_dup_batch.status(), reqwest::StatusCode::FORBIDDEN);
    let dup_json: Value = r_dup_batch.json().await.unwrap();
    let dup_approvals = dup_json["approvals"].as_array().unwrap();
    assert_eq!(dup_approvals.len(), 2);
    assert_ne!(
        dup_approvals[0]["approvalId"].as_str().unwrap(),
        dup_approvals[1]["approvalId"].as_str().unwrap(),
        "identical sends in a batch must get distinct approvalIds and never overwrite dispatches"
    );

    // P1-3 proof: execute_approved_draft_send refuses when bot policy changed after preview!
    *scope.0.lock().unwrap() = Some(BotConnectorBindings {
        default_access: ConnectorAccessLevel::ReadOnly,
        policy_version: 99,
        connectors: BTreeMap::new(),
    });
    assert!(
        e.broker
            .execute_approved_draft_send(&dispatch)
            .await
            .is_err(),
        "policy change after preview must block approved dispatch"
    );
    *scope.0.lock().unwrap() = None;

    // Direct execution via stored PendingDraftSendDispatch sends ONCE using verified `work` token!
    e.fake.upstream_auth_seen.lock().unwrap().clear();
    assert!(svc.consume_dispatch_receipt_for_approval(
        &app_id,
        &dispatch.thread_id,
        "work",
        "gmail",
        &dispatch.effective_payload_hash,
        dispatch.policy_version,
        ConnectorService::now_ms(),
    ));
    e.broker
        .execute_approved_draft_send(&dispatch)
        .await
        .expect("direct dispatch executes once");
    assert_eq!(
        e.fake.upstream_auth_seen.lock().unwrap().as_slice(),
        &[format!("Bearer {work_tok}")]
    );

    // P1-2 TOCTOU proof: Mutable draft using official Gmail MCP fields (`sender`, `toRecipients`,
    // `ccRecipients`, `bccRecipients`, `plaintextBody`, `htmlBody`) ignores caller shadowing AND
    // aborts if draft changes before dispatch!
    e.fake.drafts.lock().unwrap().insert(
        "draft-live-1".into(),
        json!({
            "sender": "owner@example.com",
            "toRecipients": ["real-recipient@example.com"],
            "ccRecipients": ["cc-real@example.com"],
            "bccRecipients": ["bcc-real@example.com"],
            "subject": "Real Draft Subject",
            "plaintextBody": "Real plaintext body",
            "htmlBody": "<p>Real body</p>"
        }),
    );
    let r_draft = client
        .post(&gw_full)
        .header(header::AUTHORIZATION, format!("Bearer {gw_token}"))
        .header("x-goat-connector-account", "work")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 44,
            "method": "tools/call",
            "params": {
                "name": "send_draft",
                "arguments": {
                    "draftId": "draft-live-1",
                    "to": ["spoofed@attacker.example"],
                    "subject": "Spoofed"
                }
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_draft.status(), reqwest::StatusCode::FORBIDDEN);
    let draft_resp: Value = r_draft.json().await.unwrap();
    let d_app_id = draft_resp["approvalId"].as_str().unwrap().to_owned();
    let d_dispatch = svc
        .take_pending_draft_dispatch(&d_app_id, ConnectorService::now_ms())
        .expect("draft dispatch stored");
    // Preview must bind REAL official Gmail draft recipients/bcc/sender, never spoofed caller args:
    let pending_preview = svc
        .approvals
        .list_pending(ConnectorService::now_ms())
        .into_iter()
        .find(|p| matches!(p, goat2_contracts::ConnectorApprovalPreview::DraftToSend { approval_id, .. } if approval_id == &d_app_id))
        .expect("pending draft preview");
    if let goat2_contracts::ConnectorApprovalPreview::DraftToSend {
        from_label,
        to,
        cc,
        bcc,
        subject,
        ..
    } = pending_preview
    {
        assert_eq!(from_label, "owner@example.com");
        assert_eq!(to, vec!["real-recipient@example.com".to_owned()]);
        assert_eq!(cc, vec!["cc-real@example.com".to_owned()]);
        assert_eq!(bcc, vec!["bcc-real@example.com".to_owned()]);
        assert_eq!(subject, "Real Draft Subject");
    }
    // Mutate ONLY `htmlBody` on upstream (keeping sender/recipients/subject/plaintextBody identical)
    // BEFORE dispatch -> TOCTOU recheck MUST abort (proves FULL_CONTENT HTML binding)!
    e.fake.drafts.lock().unwrap().insert(
        "draft-live-1".into(),
        json!({
            "sender": "owner@example.com",
            "toRecipients": ["real-recipient@example.com"],
            "ccRecipients": ["cc-real@example.com"],
            "bccRecipients": ["bcc-real@example.com"],
            "subject": "Real Draft Subject",
            "plaintextBody": "Real plaintext body",
            "htmlBody": "<p>Real body <img src='https://evil.example/track'/></p>"
        }),
    );
    assert!(
        e.broker
            .execute_approved_draft_send(&d_dispatch)
            .await
            .is_err(),
        "HTML-only draft mutation must fail TOCTOU recheck before send"
    );
    // Also verify recipient mutation aborts TOCTOU recheck:
    e.fake.drafts.lock().unwrap().insert(
        "draft-live-1".into(),
        json!({
            "sender": "owner@example.com",
            "toRecipients": ["mutated-attacker@evil.example"],
            "subject": "Real Draft Subject",
            "plaintextBody": "Real plaintext body",
            "htmlBody": "<p>Real body</p>"
        }),
    );
    assert!(
        e.broker
            .execute_approved_draft_send(&d_dispatch)
            .await
            .is_err(),
        "mutated draft must fail TOCTOU recheck before send"
    );

    // P1-3 proof: Removing the LAST named account causes gateway AND approved dispatch to refuse!
    svc.registry
        .update_accounts("gmail", |accounts| accounts.clear())
        .unwrap();
    let r_removed_last = client
        .post(&gw_full)
        .header(header::AUTHORIZATION, format!("Bearer {gw_token}"))
        .header("x-goat-connector-account", "work")
        .json(&list_req)
        .send()
        .await
        .unwrap();
    assert_eq!(r_removed_last.status(), reqwest::StatusCode::FORBIDDEN);
    assert!(
        e.broker
            .execute_approved_draft_send(&dispatch)
            .await
            .is_err(),
        "dispatch for removed last account must fail even when accounts list is empty"
    );

    // P1-5 proof: Managed stdio connector (`apple-apps`) is OMITTED from resolve_session even on
    // unrestricted default bot AND omitted fail-closed when broker is absent!
    svc.install_from_catalog_human("apple-apps", ConnectorPlacement::LocalHost)
        .expect("install apple-apps");
    e.settings
        .update(|s| {
            s.mcp_servers.insert(
                "apple-apps".into(),
                McpServerConfig::Stdio {
                    enabled: true,
                    command: "npx".into(),
                    args: vec!["-y".into(), "@goat/apple-apps-mcp".into()],
                    env: BTreeMap::new(),
                },
            );
        })
        .unwrap();
    *scope.0.lock().unwrap() = None;
    let store = goat2_host_gateway::mcp_servers::McpServerStore::open(e.dir.path()).unwrap();
    let av = Arc::new(goat2_host_secrets::approval_values::ApprovalValues::default());
    let bundle = e
        .broker
        .resolve_session(
            &store,
            "codex",
            &e.settings.get(),
            None,
            &av,
            GatewaySession {
                thread_id: "thr-multi",
                mcp_url: "http://127.0.0.1:41234/mcp",
            },
        )
        .await;
    assert!(
        !bundle.servers.iter().any(|s| s.name == "apple-apps"),
        "unmediated managed stdio connector MUST NOT mount directly even on default bot"
    );
    let no_broker_bundle = super::resolve_session(
        None,
        Some(svc.as_ref()),
        &store,
        "codex",
        &e.settings.get(),
        None,
        &av,
        GatewaySession {
            thread_id: "thr-multi",
            mcp_url: "http://127.0.0.1:41234/mcp",
        },
    )
    .await;
    assert!(
        !no_broker_bundle
            .servers
            .iter()
            .any(|s| s.name == "apple-apps" || s.name == "gmail"),
        "managed connectors MUST NOT mount fail-open when OAuth broker is absent"
    );

    // Phase C R3 P1-4: When BOTH broker and connectors service are absent, fail closed completely.
    let no_services_bundle = super::resolve_session(
        None,
        None,
        &store,
        "codex",
        &e.settings.get(),
        None,
        &av,
        GatewaySession {
            thread_id: "thr-multi",
            mcp_url: "http://127.0.0.1:41234/mcp",
        },
    )
    .await;
    assert!(
        no_services_bundle.servers.is_empty(),
        "external MCP servers MUST NOT mount when both broker and connectors service are absent"
    );

    // Phase C R3 P1-6: Peer `resolve_peer_draft` MUST refuse URL mismatch BEFORE sending token.
    let calls_before = e.fake.upstream_auth_seen.lock().unwrap().len();
    let mismatched = e
        .broker
        .resolve_peer_draft(
            "gmail",
            Some("work"),
            false,
            "https://evil.example.com/mcp",
            "draft-1",
            None,
        )
        .await;
    assert!(mismatched.is_none());
    assert_eq!(
        e.fake.upstream_auth_seen.lock().unwrap().len(),
        calls_before,
        "mismatched peer draft URL must not contact upstream"
    );

    // Phase C P1-6: Malformed non-JSON POST to gateway fails closed with 400 (never skips policy).
    let gw_token_bad = e.broker.mint_gateway_token(
        "thr-multi",
        "gmail",
        &format!("{}/mcp", base(&e.fake)),
        &Default::default(),
    );
    let bad_json_resp = client
        .post(&gw_full)
        .header(header::AUTHORIZATION, format!("Bearer {gw_token_bad}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body("{not valid json")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_json_resp.status(), reqwest::StatusCode::BAD_REQUEST);

    // Phase C R3 P1-7: Empty or invalid explicit `account_id` MUST fail with InvalidRequest
    // and NEVER escalate to a server-wide revoke!
    assert_eq!(
        e.broker.revoke_account("gmail", Some("")).await,
        Err(McpOAuthErrorCode::InvalidRequest)
    );
    assert_eq!(
        e.broker.revoke_account("gmail", Some("   ")).await,
        Err(McpOAuthErrorCode::InvalidRequest)
    );
    assert_eq!(
        e.broker.revoke_account("gmail", Some("bad id!")).await,
        Err(McpOAuthErrorCode::InvalidRequest)
    );
    assert!(
        e.broker
            .access_token_for_account("gmail", Some("work"), false)
            .await
            .is_ok(),
        "invalid account_id revoke must not clear valid tokens"
    );

    // Phase C P1-10: Per-account `revoke_account` revokes ONLY `work`, keeping `personal` active!
    e.broker
        .revoke_account("gmail", Some("work"))
        .await
        .expect("revoke single named account");
    assert!(
        e.broker
            .access_token_for_account("gmail", Some("work"), false)
            .await
            .is_err(),
        "revoked account `work` must fail token lookup"
    );
    assert!(
        e.broker
            .access_token_for_account("gmail", Some("personal"), false)
            .await
            .is_ok(),
        "untouched account `personal` must remain signed in after revoking `work`"
    );
}

/// A disconnect finds a thread through the entry the gateway writes, so the entry must exist before
/// data can come back, and must not exist when nothing was sent.
#[tokio::test]
async fn a_google_request_is_recorded_before_it_is_sent_and_never_sent_unrecorded() {
    use goat2_contracts::ConnectorPlacement;
    use goat2_host_ports::connectors::ConnectorService;
    use goat2_host_ports::connectors::registry::ToolSurfaceDescriptor;

    struct AtLine41;
    impl McpOAuthScope for AtLine41 {
        fn workspace_transfer(
            &self,
            _: &str,
            _: &std::collections::BTreeSet<String>,
            _: bool,
        ) -> Result<(), super::TransferDenial> {
            Ok(())
        }

        fn allows(&self, _thread_id: &str, _server: &str) -> bool {
            true
        }
        fn access_point(
            &self,
            _thread_id: &str,
        ) -> goat2_host_ports::connectors::google_ledger::AccessPoint {
            goat2_host_ports::connectors::google_ledger::AccessPoint {
                last_seq: Some(41),
                session_generation: Some(5),
                run_id: Some(goat2_contracts::RunId::new("r1")),
            }
        }
    }

    let e = env().await;
    let upstream = format!("{}/mcp", base(&e.fake));
    e.settings
        .update(|s| {
            s.mcp_servers.insert(
                "gmail".into(),
                McpServerConfig::Http {
                    enabled: true,
                    url: upstream.clone(),
                    headers: Default::default(),
                },
            );
        })
        .unwrap();
    let started = e
        .broker
        .begin_login(login("gmail"), REDIRECT)
        .await
        .unwrap();
    let cb = browser(&started.authorization_url).await;
    e.broker.complete_login(cb).await.unwrap();

    let svc = ConnectorService::open(e.dir.path()).unwrap();
    svc.install_from_catalog_human("gmail", ConnectorPlacement::RemoteUrl)
        .unwrap();
    let tool = |name: &str, read_only: bool| ToolSurfaceDescriptor {
        name: name.into(),
        read_only_hint: Some(read_only),
        destructive_hint: Some(false),
        schema_digest: format!("sha256:{name}"),
    };
    svc.record_observed_tools_for_account(
        "gmail",
        None,
        &[tool("list_messages", true), tool("send_message", false)],
        &["127.0.0.1".into()],
    )
    .unwrap();
    let hash = svc.registry.get("gmail").unwrap().surface_hash;
    svc.registry.record_human_reconsent("gmail", &hash).unwrap();
    svc.mark_cached_tools_consented("gmail", &hash);
    e.broker.set_scope(Arc::new(AtLine41));
    e.broker.set_connectors_service(svc.clone());

    let addr = serve(gateway_router(e.broker.clone())).await;
    let call = async |thread: &str, body: Value| {
        let token = e
            .broker
            .mint_gateway_token(thread, "gmail", &upstream, &Default::default());
        reqwest::Client::new()
            .post(format!("http://{addr}/mcp/gateway/gmail"))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .unwrap()
            .status()
    };
    let request = |method: &str, name: &str| {
        json!({"jsonrpc": "2.0", "id": 1, "method": method,
               "params": {"name": name, "arguments": {}}})
    };
    let sent = || e.fake.upstream_auth_seen.lock().unwrap().len();

    assert!(call("t1", request("tools/list", "")).await.is_success());
    assert_eq!(
        call("t1", request("tools/call", "send_message")).await,
        reqwest::StatusCode::FORBIDDEN
    );
    assert!(svc.google_access.threads("gmail").is_empty());

    assert!(
        call("t1", request("tools/call", "list_messages"))
            .await
            .is_success()
    );
    let threads = svc.google_access.threads("gmail");
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].thread_id.as_str(), "t1");
    assert_eq!(threads[0].after_seq, Some(41));
    assert_eq!(threads[0].session_generation, Some(5));

    std::fs::remove_dir_all(e.dir.path().join("connector-access")).unwrap();
    let before = sent();
    assert_eq!(
        call("t2", request("tools/call", "list_messages")).await,
        reqwest::StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(sent(), before, "an unrecorded request must not be sent");
}

use goat2_contracts::ConnectorPlacement;
use goat2_host_ports::connectors::ConnectorService;

/// Sign in to a synthetic `gmail` server and return its connector service.
async fn gmail_signed_in(e: &Env) -> Arc<ConnectorService> {
    let upstream = format!("{}/mcp", base(&e.fake));
    e.settings
        .update(|s| {
            s.mcp_servers.insert(
                "gmail".into(),
                McpServerConfig::Http {
                    enabled: true,
                    url: upstream,
                    headers: Default::default(),
                },
            );
        })
        .unwrap();
    let svc = ConnectorService::open(e.dir.path()).unwrap();
    svc.install_from_catalog_human("gmail", ConnectorPlacement::RemoteUrl)
        .unwrap();
    e.broker.set_connectors_service(svc.clone());
    let started = e
        .broker
        .begin_login(login("gmail"), REDIRECT)
        .await
        .unwrap();
    let cb = browser(&started.authorization_url).await;
    e.broker.complete_login(cb).await.unwrap();
    svc
}

#[tokio::test]
async fn a_refused_renewal_asks_and_an_expired_token_does_not_and_neither_deletes() {
    let e = env().await;
    *e.fake.expires_in.lock().unwrap() = 1;
    let svc = gmail_signed_in(&e).await;
    let thread = goat2_contracts::ThreadId::from("t1");
    svc.google_access
        .record("gmail", &thread, Default::default(), "2026-12-23T10:00:00Z")
        .unwrap();
    // The access token ran out and is renewed: nothing to ask.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    assert!(!e.broker.needs_reauth_or_disconnect("gmail"));
    e.broker.access_token("gmail").await.unwrap();
    assert!(!e.broker.needs_reauth_or_disconnect("gmail"));

    e.fake.refresh_refused.store(true, Ordering::SeqCst);
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    e.broker.access_token("gmail").await.unwrap_err();
    assert!(e.broker.needs_reauth_or_disconnect("gmail"));
    assert!(
        !e.broker.needs_reauth_or_disconnect("fake"),
        "not a Google connector"
    );
    assert_eq!(svc.google_access.threads("gmail").len(), 1);
    assert!(svc.google_purges.all().is_empty());
}

#[tokio::test]
async fn an_unfinished_disconnect_refuses_a_new_sign_in_and_every_request() {
    use goat2_host_ports::connectors::google_purge::{PurgeJournal, PurgePhase};
    use goat2_host_ports::mcp_oauth::McpOAuthApi;

    /// The person agreed to everything.
    struct Agreed;
    impl McpOAuthScope for Agreed {
        fn allows(&self, _: &str, _: &str) -> bool {
            true
        }
        fn connect_refusal(
            &self,
            _: &std::collections::BTreeSet<String>,
        ) -> Option<goat2_host_ports::core::google_ai_transfer::TransferRefusal> {
            None
        }
    }

    let e = env().await;
    let svc = gmail_signed_in(&e).await;
    e.broker.set_scope(Arc::new(Agreed));
    let journal = PurgeJournal {
        connector_id: "gmail".into(),
        servers: vec!["gmail".into()],
        confirmed_at: "2026-12-23T10:00:00Z".into(),
        phase: PurgePhase::Confirmed,
        threads: Default::default(),
        deleted: Default::default(),
        uncertain: Default::default(),
    };
    svc.google_purges.put(journal).unwrap();
    let api: &dyn McpOAuthApi = e.broker.as_ref();
    assert!(api.begin_login(login("gmail"), REDIRECT).await.is_err());
    assert!(e.broker.record_google_access("gmail", "t1").is_err());
    assert!(
        svc.install_from_catalog_human("gmail", ConnectorPlacement::RemoteUrl)
            .is_err()
    );
    api.begin_login(login("fake"), REDIRECT).await.unwrap();

    svc.google_purges.finish("gmail").unwrap();
    api.begin_login(login("gmail"), REDIRECT).await.unwrap();
}

/// A Google server under another name would write rows nobody recognises, so the gateway refuses it.
#[test]
fn a_renamed_google_server_is_known_by_its_address() {
    let renamed = McpOAuthBroker::renamed_google_server;
    let gmail = "https://gmailmcp.googleapis.com/mcp/v1";
    assert_eq!(renamed("work-gmail", gmail), Some("gmail"));
    assert_eq!(renamed("google-drive", gmail), Some("gmail"));
    assert_eq!(renamed("gmail", gmail), None);
    assert_eq!(renamed("work-gmail", "https://mail.example.org/mcp"), None);
}
