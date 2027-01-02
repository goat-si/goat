//! NetGuard-pinned upstream request preparation, dispatch, and 401/403 OAuth challenge +
//! single-retry auth resolution.

use axum::body::Bytes;
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::Response;
use serde_json::Value;

use super::super::McpOAuthBroker;
use super::super::challenge::parse_bearer_challenge_headers;
use super::super::declarative::{Prepared, as_upstream_response};
use super::super::host_call::HostCall;
use super::super::net_guard::EndpointPolicy;
use super::super::refresh::TokenFailure;
use super::super::refusal_text::server_label;
use super::super::replay_gate::ReplayGate;
use super::super::session_loss::SecondChance;
use super::super::tool_lists::{LostCall, may_have_arrived};
use super::errors::{
    record_and_insufficient_scope, refresh_unavailable, refusal, sign_in_message,
    sign_in_required_with_challenge, sign_in_required_with_reason,
};
use super::grants::GatewayGrant;

/// Dedicated connect deadline for opening upstream SSE streams before response headers arrive.
/// Keeps stream-open transport stalls cleanly separated from 401/403 auth & scope step-up
/// challenges while leaving post-open SSE streams and slow synchronous POST tool calls unbounded.
pub(in crate::oauth) const SSE_CONNECT_DEADLINE: std::time::Duration =
    std::time::Duration::from_secs(15);

/// Request headers passed upstream (everything else, including the gateway bearer and any
/// cookie, stays here).
const FORWARD_REQUEST_HEADERS: [&str; 5] = [
    "accept",
    "content-type",
    "mcp-session-id",
    "mcp-protocol-version",
    "last-event-id",
];

/// One gateway call's upstream request, sent again after a refresh and in a new session ([SecondChance]).
pub(in crate::oauth) struct Upstream<'a> {
    pub(super) broker: &'a McpOAuthBroker,
    pub(super) grant: &'a GatewayGrant,
    pub(super) policy: EndpointPolicy,
    pub(super) method: &'a Method,
    pub(super) incoming: &'a HeaderMap,
    pub(super) body: &'a Bytes,
    /// Set when the server is a declarative connector: the engine takes the place of the MCP server.
    pub(super) declarative: Option<&'a goat2_host_ports::connectors::declarative::Connector>,
    /// The answer when the request arrived and nothing came back.
    pub(super) lost: Option<&'a LostCall>,
}

impl<'a> Upstream<'a> {
    /// The same request with the headers of another session.
    pub(in crate::oauth) fn with_headers<'b>(&'b self, incoming: &'b HeaderMap) -> Upstream<'b> {
        Upstream { incoming, ..*self }
    }

    /// The server's address is checked against the policy fixed at sign-in on every call and
    /// the request is pinned to the checked address, so a name that later resolves to a
    /// private, loopback or metadata address never receives the bearer.
    ///
    /// For a request that was sent before. allowed looks once more at what the person allows, after the last wait
    /// before the sending: a refresh, a new session and the name lookup take time.
    pub(in crate::oauth) async fn send_again(
        &self,
        authorization: Option<&str>,
        allowed: impl FnOnce() -> Result<(), Response>,
    ) -> Result<reqwest::Response, Response> {
        let req = self.prepare(authorization).await?;
        allowed()?;
        self.dispatch(req).await
    }

    fn is_sse_stream_open(&self) -> bool {
        if self.method == &Method::GET {
            return true;
        }
        self.incoming
            .get(header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|accept| {
                let lower = accept.to_ascii_lowercase();
                lower.contains("text/event-stream") && !lower.contains("application/json")
            })
    }

    /// Sends a request [Self::prepare] built.
    pub(super) async fn dispatch(&self, prepared: Prepared) -> Result<reqwest::Response, Response> {
        let (client, req) = match prepared {
            Prepared::Http(client, req) => (client, *req),
            Prepared::Declarative(calls) => {
                let exchange = self
                    .broker
                    .dispatch_declarative(&self.grant.server, calls)
                    .await;
                return Ok(as_upstream_response(exchange));
            }
        };
        let server = server_label(&self.grant.server);
        let req_url = req.url().clone();
        let response = if self.is_sse_stream_open() {
            let deadline = self.broker.sse_connect_deadline();
            match tokio::time::timeout(deadline, client.execute(req)).await {
                Ok(res) => res,
                Err(_) => {
                    return Err(refusal(
                        StatusCode::GATEWAY_TIMEOUT,
                        "mcp_gateway_sse_connect_timeout",
                        format!("Timed out opening the SSE stream to MCP server '{server}'."),
                    ));
                }
            }
        } else {
            client.execute(req).await
        };
        response.map_err(|error| {
            let _ = goat2_host_kit::outbound::observe_reqwest_error(&req_url, &error, None);
            if let Some(lost) = self.lost.filter(|_| may_have_arrived(&error)) {
                return lost.response();
            }
            refusal(
                StatusCode::BAD_GATEWAY,
                "mcp_gateway_upstream_unreachable",
                format!("The MCP server '{server}' could not be reached."),
            )
        })
    }

    /// Checks the address and builds the concrete request, sending nothing: every error a send
    /// could raise before it leaves the host surfaces here, before any receipt is spent.
    pub(super) async fn prepare(&self, authorization: Option<&str>) -> Result<Prepared, Response> {
        let server = server_label(&self.grant.server);
        if self.grant.has_forbidden_header
            || self
                .grant
                .headers
                .keys()
                .any(|name| goat2_contracts::is_forbidden_mcp_http_header(name))
        {
            return Err(refusal(
                StatusCode::FORBIDDEN,
                "mcp_gateway_forbidden_header",
                format!(
                    "The MCP server '{server}' configures a forbidden HTTP header and cannot be contacted."
                ),
            ));
        }
        let has_placeholder =
            goat2_contracts::contains_unresolved_secret_placeholder(&self.grant.upstream_url)
                || self
                    .grant
                    .headers
                    .values()
                    .any(|value| goat2_contracts::contains_unresolved_secret_placeholder(value))
                || authorization
                    .is_some_and(goat2_contracts::contains_unresolved_secret_placeholder);
        if has_placeholder {
            return Err(refusal(
                StatusCode::BAD_REQUEST,
                "mcp_gateway_unresolved_placeholder",
                format!(
                    "The MCP server '{server}' contains an unresolved secret placeholder and will not be contacted."
                ),
            ));
        }
        if let Some(connector) = self.declarative {
            // Only a sign-in counts here. A header configured for the server is never sent for it.
            let token = authorization
                .filter(|_| self.grant.configured.is_none())
                .and_then(|value| value.strip_prefix("Bearer "));
            return self
                .broker
                .prepare_declarative(connector, token, self.method, self.body)
                .await
                .map(Prepared::Declarative);
        }
        if !self.body.is_empty() {
            let surface = format!("mcp:{}", self.grant.server);
            let canonical = goat2_host_secrets::canonical_jsonrpc_egress_payload(self.body);
            goat2_host_secrets::scan_outbound_egress_with_receipt_key(
                &surface,
                &self.grant.thread_id,
                self.body,
                &canonical,
            )
            .map_err(|hold| refusal(StatusCode::FORBIDDEN, hold.code, hold.confirmation_prompt))?;
        }
        let unsafe_upstream = || {
            refusal(
                StatusCode::FORBIDDEN,
                "mcp_gateway_unsafe_upstream",
                format!("The MCP server '{server}' now points to an address GOAT will not call."),
            )
        };
        let checked = self
            .broker
            .guard
            .check(&self.grant.upstream_url, self.policy)
            .await
            .map_err(|_| unsafe_upstream())?;
        let client = self
            .broker
            .guard
            .streaming_client_for(&checked)
            .map_err(|_| unsafe_upstream())?;
        let mut req = client
            .request(self.method.clone(), checked.url.clone())
            .body(self.body.clone());
        for (name, value) in &self.grant.headers {
            req = req.header(name.as_str(), value.as_str());
        }
        for name in FORWARD_REQUEST_HEADERS {
            if let Some(value) = self.incoming.get(name) {
                req = req.header(name, value.clone());
            }
        }
        if let Some(authorization) = authorization {
            req = req.header(header::AUTHORIZATION, authorization);
        }
        let req = req.build().map_err(|_| unsafe_upstream())?;
        Ok(Prepared::Http(client, Box::new(req)))
    }
}

pub(super) struct AuthResolutionContext<'a> {
    pub(super) broker: &'a McpOAuthBroker,
    pub(super) grant: &'a GatewayGrant,
    pub(super) server: &'a str,
    pub(super) shown: &'a str,
    pub(super) active_account: Option<&'a str>,
    pub(super) allow_legacy_fallback: bool,
    pub(super) policy: EndpointPolicy,
    pub(super) token: Option<&'a str>,
    pub(super) answers: bool,
    pub(super) parsed_json: Option<&'a Value>,
    pub(super) body: &'a [u8],
}

/// Resolves 401/403 OAuth challenges on the initial upstream response, performing at most one
/// token refresh + replay-safe retry (Gate D-1 P1-3) and never asking for OAuth sign-in when a
/// static configured Authorization header was refused.
pub(super) async fn resolve_upstream_auth(
    ctx: &AuthResolutionContext<'_>,
    up: &Upstream<'_>,
    chance: &mut SecondChance<'_>,
    call: &mut HostCall,
    gate: &ReplayGate<'_>,
    first: reqwest::Response,
) -> Result<reqwest::Response, Response> {
    // No sign-in replaces a configured header, so its refusal asks for none.
    if ctx.grant.configured.is_some() {
        if first.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Err(refusal(
                StatusCode::BAD_GATEWAY,
                "mcp_gateway_header_refused",
                format!(
                    "The MCP server '{}' refused its configured Authorization header. Check it in GOAT Settings > Skills & MCP.",
                    ctx.shown
                ),
            ));
        }
        return Ok(first);
    }

    if first.status() == reqwest::StatusCode::UNAUTHORIZED {
        let first_challenge = parse_bearer_challenge_headers(first.headers(), ctx.policy);
        if let Some(ch) = first_challenge
            .as_ref()
            .filter(|c| c.is_insufficient_scope())
        {
            return Err(record_and_insufficient_scope(
                ctx.broker,
                ctx.server,
                ctx.active_account,
                &ctx.grant.upstream_url,
                ctx.body,
                ch,
            ));
        }
        let Some(token) = ctx.token else {
            if let Some(ref c) = first_challenge {
                ctx.broker.record_challenge(
                    ctx.server,
                    ctx.active_account,
                    &ctx.grant.upstream_url,
                    c.clone(),
                );
                ctx.broker.note_change();
            }
            return Err(sign_in_required_with_challenge(
                ctx.server,
                ctx.active_account,
                ctx.body,
                "mcp_oauth_sign_in_required",
                sign_in_message(ctx.server),
                first_challenge.as_ref(),
            ));
        };
        drop(first);
        let refreshed = ctx
            .broker
            .refresh_token(
                ctx.server,
                ctx.active_account,
                ctx.allow_legacy_fallback,
                Some(&ctx.grant.upstream_url),
                token,
            )
            .await;
        if refreshed == Err(TokenFailure::Transient) {
            return Err(refresh_unavailable(ctx.server));
        }
        let Ok(fresh) = refreshed else {
            if let Some(ref c) = first_challenge {
                ctx.broker.record_challenge(
                    ctx.server,
                    ctx.active_account,
                    &ctx.grant.upstream_url,
                    c.clone(),
                );
            }
            return Err(sign_in_required_with_challenge(
                ctx.server,
                ctx.active_account,
                ctx.body,
                "mcp_oauth_sign_in_required",
                sign_in_message(ctx.server),
                first_challenge.as_ref(),
            ));
        };
        // Gate D-1 P1-3 invariant: ONLY auto-retry once on 401 when EVERY item in the body is
        // independently host-verified replay-safe. Never resend non-replayable writes or mixed batches!
        let tool_meta = ctx
            .broker
            .connectors_service()
            .map(|svc| svc.cached_tool_meta_for_account(ctx.server, ctx.active_account))
            .unwrap_or_default();
        // An answer the server refused with 401 reached nothing, and the engine cannot send it again.
        let replay_safe = ctx.answers || ctx.parsed_json.is_some_and(|payload| {
            goat2_host_ports::connectors::scope::BotScopeEvaluator::is_host_verified_replay_safe_on_401(
                ctx.server,
                &tool_meta,
                payload,
            )
        });
        if !replay_safe {
            return Err(sign_in_required_with_reason(
                ctx.server,
                ctx.body,
                "write_auth_retry_required",
                format!(
                    "Token refreshed for '{}', but this non-replayable write/batch request was not automatically resubmitted. Verify state and retry explicitly.",
                    ctx.shown
                ),
            ));
        }
        let fresh_authorization = format!("Bearer {fresh}");
        // discipline-allow: suppression-reason the error is the HTTP answer, as elsewhere in the gateway
        #[allow(clippy::result_large_err)]
        let allowed = || gate.check();
        let again = match up.send_again(Some(&fresh_authorization), allowed).await {
            Ok(resp) => {
                chance
                    .take(up, call, Some(&fresh_authorization), resp)
                    .await
            }
            refused => refused,
        };
        return match again {
            Ok(resp) if resp.status() == reqwest::StatusCode::UNAUTHORIZED => {
                let retry_challenge =
                    parse_bearer_challenge_headers(resp.headers(), ctx.policy).or(first_challenge);
                if let Some(ch) = retry_challenge
                    .as_ref()
                    .filter(|c| c.is_insufficient_scope())
                {
                    return Err(record_and_insufficient_scope(
                        ctx.broker,
                        ctx.server,
                        ctx.active_account,
                        &ctx.grant.upstream_url,
                        ctx.body,
                        ch,
                    ));
                }
                if let Some(ref c) = retry_challenge {
                    ctx.broker.record_challenge(
                        ctx.server,
                        ctx.active_account,
                        &ctx.grant.upstream_url,
                        c.clone(),
                    );
                }
                ctx.broker
                    .mark_rejected_for_account(
                        ctx.server,
                        ctx.active_account,
                        ctx.allow_legacy_fallback,
                        &fresh,
                    )
                    .await;
                Err(sign_in_required_with_challenge(
                    ctx.server,
                    ctx.active_account,
                    ctx.body,
                    "mcp_oauth_sign_in_required",
                    sign_in_message(ctx.server),
                    retry_challenge.as_ref(),
                ))
            }
            Ok(resp) if resp.status() == reqwest::StatusCode::FORBIDDEN => {
                if let Some(challenge) = parse_bearer_challenge_headers(resp.headers(), ctx.policy)
                    .filter(|c| c.is_insufficient_scope())
                {
                    return Err(record_and_insufficient_scope(
                        ctx.broker,
                        ctx.server,
                        ctx.active_account,
                        &ctx.grant.upstream_url,
                        ctx.body,
                        &challenge,
                    ));
                }
                Ok(resp)
            }
            Ok(resp) => Ok(resp),
            Err(resp) => Err(resp),
        };
    }

    if first.status() == reqwest::StatusCode::FORBIDDEN
        && let Some(challenge) = parse_bearer_challenge_headers(first.headers(), ctx.policy)
            .filter(|c| c.is_insufficient_scope())
    {
        return Err(record_and_insufficient_scope(
            ctx.broker,
            ctx.server,
            ctx.active_account,
            &ctx.grant.upstream_url,
            ctx.body,
            &challenge,
        ));
    }

    Ok(first)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use axum::Router;
    use axum::http::{StatusCode, header};
    use axum::response::IntoResponse;
    use axum::routing::get;
    use goat2_contracts::{McpOAuthClientKind, McpOAuthState, McpServerConfig};
    use goat2_host_secrets::mcp_oauth_store::{McpOAuthRecord, McpOAuthTokenStore};
    use goat2_host_storage::SettingsStore;

    use super::super::super::{McpOAuthBroker, NetGuard, gateway_router, now_ms};

    #[tokio::test]
    async fn sse_connect_deadline_separates_stream_open_timeout_from_403_step_up() {
        let hang = Arc::new(AtomicBool::new(true));
        let hang_srv = hang.clone();
        let up = Router::new().route(
            "/mcp",
            get(move || {
                let hang = hang_srv.clone();
                async move {
                    if hang.load(Ordering::SeqCst) {
                        futures_util::future::pending::<()>().await;
                    }
                    (
                        StatusCode::FORBIDDEN,
                        [(
                            header::WWW_AUTHENTICATE,
                            r#"Bearer error="insufficient_scope", scope="mcp:stream""#,
                        )],
                    )
                        .into_response()
                }
            }),
        );
        let up_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_base = format!("http://{}", up_listener.local_addr().unwrap());
        tokio::spawn(async move {
            let _ = axum::serve(up_listener, up).await;
        });

        let dir = tempfile::tempdir().unwrap();
        let settings = Arc::new(SettingsStore::open(dir.path()));
        let url = format!("{up_base}/mcp");
        settings
            .update(|s| {
                s.mcp_servers.insert(
                    "fake".into(),
                    McpServerConfig::Http {
                        enabled: true,
                        url: url.clone(),
                        headers: BTreeMap::new(),
                    },
                );
            })
            .unwrap();
        let store = McpOAuthTokenStore::open(dir.path()).unwrap();
        store
            .save(&McpOAuthRecord {
                server: "fake".into(),
                account_id: None,
                account_label: None,
                server_url: url.clone(),
                resource: url.clone(),
                issuer: up_base.clone(),
                token_endpoint: format!("{up_base}/token"),
                registration_endpoint: None,
                revocation_endpoint: None,
                client_id: "cid".into(),
                client_secret: None,
                token_endpoint_auth_method: "none".into(),
                client_kind: McpOAuthClientKind::Dynamic,
                access_token: "at-1".into(),
                refresh_token: None,
                expires_at_ms: Some(now_ms() + 3_600_000),
                scopes: vec![],
                state: McpOAuthState::Connected,
                last_error: None,
                updated_at_ms: now_ms(),
                google_scope_tier: None,
                google_granted_scopes: Vec::new(),
            })
            .unwrap();
        let broker = Arc::new(McpOAuthBroker::new(
            store,
            settings.clone(),
            NetGuard::system(),
        ));
        broker.set_sse_connect_deadline(Duration::from_millis(120));
        let tok = broker.mint_gateway_token("thr-sse", "fake", &url, &BTreeMap::new());
        let gw_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gw_addr = gw_listener.local_addr().unwrap();
        let router = gateway_router(broker.clone());
        tokio::spawn(async move {
            let _ = axum::serve(gw_listener, router).await;
        });

        let resp = reqwest::Client::new()
            .get(format!("http://{gw_addr}/mcp/gateway/fake"))
            .header("authorization", format!("Bearer {tok}"))
            .header("accept", "text/event-stream")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 504);
        assert!(
            resp.text()
                .await
                .unwrap()
                .contains("mcp_gateway_sse_connect_timeout")
        );
        assert_eq!(
            broker.connection(&settings.get(), "fake").state,
            McpOAuthState::Connected
        );

        hang.store(false, Ordering::SeqCst);
        let resp_403 = reqwest::Client::new()
            .get(format!("http://{gw_addr}/mcp/gateway/fake"))
            .header("authorization", format!("Bearer {tok}"))
            .header("accept", "text/event-stream")
            .send()
            .await
            .unwrap();
        assert_eq!(resp_403.status().as_u16(), 401);
        assert!(
            resp_403
                .text()
                .await
                .unwrap()
                .contains("mcp_oauth_insufficient_scope")
        );
        assert_eq!(
            broker.pending_challenge("fake", None).unwrap().scopes,
            vec!["mcp:stream"]
        );
    }
}
