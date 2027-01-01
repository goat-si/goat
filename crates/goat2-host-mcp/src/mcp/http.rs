//! The authenticated streamable HTTP routers: token auth, runtime challenges and router builders;
//! moved out of `mcp/mod.rs` unchanged (R3-SPLIT-HOST-CORE-MCP-MOD).

use super::*;

#[derive(Clone)]
struct AuthState {
    host: Arc<dyn McpHost>,
    challenges: Arc<crate::http_guard::McpChallengeStore>,
    require_challenge: bool,
}

#[derive(Clone)]
struct VerifiedMcpToken(String);

impl std::fmt::Debug for VerifiedMcpToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("VerifiedMcpToken(<redacted>)")
    }
}

/// Headers a proxy adds to what it passes on.
const PROXY_HEADERS: &[&str] = &[
    "forwarded",
    "via",
    "x-forwarded-for",
    "x-forwarded-host",
    "x-forwarded-proto",
    "x-real-ip",
];

/// Whether the request names this computer itself and no proxy passed it on. The listener is on loopback only, so what
/// comes from elsewhere came through something on this computer. A raw tunnel that keeps the address looks local.
pub(super) fn is_from_this_computer(headers: &axum::http::HeaderMap) -> bool {
    let named = headers
        .get(axum::http::header::HOST)
        .and_then(|host| host.to_str().ok())
        .and_then(|host| crate::http_guard::parse_host_header(host).ok());
    named.is_some_and(|(host, _)| crate::http_guard::DEFAULT_ALLOWED_HOSTS.contains(&host.as_str()))
        && !PROXY_HEADERS.iter().any(|name| headers.contains_key(*name))
}

async fn auth(
    axum::extract::State(state): axum::extract::State<AuthState>,
    mut req: Request<Body>,
    next: Next,
) -> Response {
    use axum::response::IntoResponse;
    let Some(token) = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::to_owned)
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Some(grant) = state.host.grant(&token) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if (grant.client.as_ref()).is_some_and(|client| client.is_aside_connection()) {
        req = match aside_connection::admit(req).await {
            Ok(req) => req,
            Err(refused) => return refused,
        };
    }
    let path = req.uri().path().to_owned();
    if path == crate::http_guard::MCP_RUNTIME_CHALLENGE_PATH {
        req.extensions_mut().insert(grant);
        req.extensions_mut().insert(VerifiedMcpToken(token));
        return next.run(req).await;
    }
    if let Err(rejection) = state.challenges.precheck_headers(
        req.headers(),
        &token,
        req.method(),
        &path,
        state.require_challenge,
    ) {
        return rejection.into_response();
    }
    let opened_by_aside = aside_turn::OpenedByAside::default();
    req.extensions_mut().insert(opened_by_aside.clone());
    req.extensions_mut().insert(grant);
    let mut answer = next.run(req).await;
    opened_by_aside.mark(answer.headers_mut());
    answer
}

async fn issue_runtime_challenge(
    axum::extract::State(challenges): axum::extract::State<
        Arc<crate::http_guard::McpChallengeStore>,
    >,
    axum::extract::Extension(verified): axum::extract::Extension<VerifiedMcpToken>,
) -> Response {
    use axum::http::{HeaderName, HeaderValue, header};
    use axum::response::IntoResponse;
    let challenge = challenges.issue(&verified.0);
    let mut response = (StatusCode::OK, axum::Json(challenge)).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    response
}

/// Build the authenticated streamable HTTP MCP router.
pub fn router(host: Arc<dyn McpHost>) -> Router {
    router_with_challenge_store(
        host,
        Arc::new(crate::http_guard::McpChallengeStore::new()),
        crate::http_guard::require_mcp_challenge_from_env(),
    )
}

/// Build the authenticated streamable HTTP MCP router backed by a caller-supplied
/// [circuit_breaker::McpCircuitBreaker].
pub fn router_with_circuit_breaker(
    host: Arc<dyn McpHost>,
    breaker: circuit_breaker::McpCircuitBreaker,
) -> Router {
    let server = Service {
        host: host.clone(),
        reservations: Arc::new(Mutex::new(HashMap::new())),
        own_keys: match host.keys() {
            Some(_) => Keys::Memory,
            None => keys::open_handle(host.data_dir()).0,
        },
        operations: operations::OperationRegistry::new(host.data_dir()),
        history_reads: Arc::new(tokio::sync::Semaphore::new(HISTORY_READ_CONCURRENCY_LIMIT)),
        listen_sessions: Arc::new(ListenSessionTracker::default()),
        event_bus: Arc::clone(events::global_mcp_event_bus()),
        exec_approval_gate: Arc::new(exec_approval_gate::McpExecApprovalGate::new()),
        private_threads: PrivateThreads::default(),
        #[cfg(test)]
        producer_entry: None,
    };
    router_with_service_challenges_and_breaker(
        host,
        server,
        Arc::new(crate::http_guard::McpChallengeStore::new()),
        crate::http_guard::require_mcp_challenge_from_env(),
        breaker,
    )
}

/// Build the authenticated streamable HTTP MCP router backed by a caller-supplied
/// [crate::http_guard::McpChallengeStore].
pub fn router_with_challenge_store(
    host: Arc<dyn McpHost>,
    challenges: Arc<crate::http_guard::McpChallengeStore>,
    require_challenge: bool,
) -> Router {
    let server = Service {
        host: host.clone(),
        reservations: Arc::new(Mutex::new(HashMap::new())),
        own_keys: match host.keys() {
            Some(_) => Keys::Memory,
            None => keys::open_handle(host.data_dir()).0,
        },
        operations: operations::OperationRegistry::new(host.data_dir()),
        history_reads: Arc::new(tokio::sync::Semaphore::new(HISTORY_READ_CONCURRENCY_LIMIT)),
        listen_sessions: Arc::new(ListenSessionTracker::default()),
        event_bus: Arc::clone(events::global_mcp_event_bus()),
        exec_approval_gate: Arc::new(exec_approval_gate::McpExecApprovalGate::new()),
        private_threads: PrivateThreads::default(),
        #[cfg(test)]
        producer_entry: None,
    };
    router_with_service_challenges_and_breaker(
        host,
        server,
        challenges,
        require_challenge,
        circuit_breaker::McpCircuitBreaker::with_default_config(),
    )
}

#[cfg(all(test, unix))]
pub(super) fn router_with_service(host: Arc<dyn McpHost>, server: Service) -> Router {
    router_with_service_challenges_and_breaker(
        host,
        server,
        Arc::new(crate::http_guard::McpChallengeStore::new()),
        crate::http_guard::require_mcp_challenge_from_env(),
        circuit_breaker::McpCircuitBreaker::with_default_config(),
    )
}

fn router_with_service_challenges_and_breaker(
    host: Arc<dyn McpHost>,
    server: Service,
    challenges: Arc<crate::http_guard::McpChallengeStore>,
    require_challenge: bool,
    breaker: circuit_breaker::McpCircuitBreaker,
) -> Router {
    let guarded = CircuitGuardedService {
        inner: server,
        breaker,
    };
    let service = StreamableHttpService::new(
        move || Ok(guarded.clone()),
        Arc::new(NeverSessionManager::default()),
        StreamableHttpServerConfig::default()
            .with_legacy_session_mode(false)
            .with_json_response(true)
            .enforce_origin_validation(),
    );
    let auth_state = AuthState {
        host,
        challenges: challenges.clone(),
        require_challenge,
    };
    Router::new()
        .route_service("/mcp", service)
        .route(
            crate::http_guard::MCP_RUNTIME_CHALLENGE_PATH,
            axum::routing::post(issue_runtime_challenge).with_state(challenges),
        )
        .layer(middleware::from_fn_with_state(auth_state, auth))
}
