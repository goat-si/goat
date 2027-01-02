//! What the host itself sends to an external MCP server for a running gateway session: its answers to the server's requests
//! and the further pages of a tool list. Every send makes the checks of a gateway call again, because a person may have
//! taken the server, the account or the thread's access away since the session's last call.

use std::sync::Arc;
use std::time::Duration;

use axum::http::{HeaderMap, HeaderName, Method, header};
use goat2_contracts::{McpServerConfig, SessionScope};
use serde_json::Value;

use super::McpOAuthBroker;
use super::credential::UpstreamCredential;
use super::gateway::GatewayGrant;
use super::server_requests::ServerSession;
use super::tool_lists::ListOf;

/// Time to reach the server and get the head of its answer.
const SEND_TIME: Duration = Duration::from_secs(30);

/// The headers that name the MCP session of the call this belongs to.
const SESSION_HEADERS: [&str; 2] = ["mcp-session-id", "mcp-protocol-version"];

/// One gateway call's session, account and access.
#[derive(Clone)]
pub(super) struct HostCall {
    pub(super) broker: Arc<McpOAuthBroker>,
    pub(super) grant: GatewayGrant,
    pub(super) account_id: Option<String>,
    pub(super) needs_no_sign_in: bool,
    /// The connector is in the registry, so its own scope rules apply.
    pub(super) registered: bool,
    pub(super) headers: HeaderMap,
}

impl HostCall {
    /// The session headers of a call.
    pub(super) fn session_headers(incoming: &HeaderMap) -> HeaderMap {
        SESSION_HEADERS
            .into_iter()
            .filter_map(|name| Some((HeaderName::from_static(name), incoming.get(name)?.clone())))
            .collect()
    }

    /// Takes the session the server opened with this answer, when the call had none.
    pub(super) fn adopt_session(&mut self, answer: &HeaderMap) {
        for (name, value) in Self::session_headers(answer) {
            if let Some(name) = name {
                self.headers.entry(name).or_insert(value);
            }
        }
    }

    pub(super) fn broker(&self) -> &McpOAuthBroker {
        &self.broker
    }

    pub(super) fn thread_id(&self) -> &str {
        &self.grant.thread_id
    }

    pub(super) fn server(&self) -> &str {
        &self.grant.server
    }

    pub(super) fn session(&self) -> &Arc<ServerSession> {
        &self.grant.session
    }

    /// Whose tool list the server sends in this call.
    pub(super) fn list_of(&self) -> ListOf<'_> {
        ListOf {
            server: &self.grant.server,
            account_id: self.account_id.as_deref(),
            url: &self.grant.upstream_url,
        }
    }

    /// Whether this session may still reach the server with this account.
    pub(super) fn still_allowed(&self) -> bool {
        let (broker, server) = (&self.broker, self.server());
        if !broker.is_live(&self.grant) {
            return false;
        }
        let Some(limits) = broker.limits_for(self.thread_id(), server) else {
            return false;
        };
        let same_address = matches!(
            broker.settings.get().mcp_servers.get(server),
            Some(McpServerConfig::Http { enabled: true, url, .. }) if *url == self.grant.upstream_url
        );
        let account = self.account_id.as_deref();
        let connector = broker
            .connectors_service()
            .and_then(|svc| svc.registry.get(server));
        same_address
            && self.registered == connector.is_some()
            && connector.is_none_or(|record| {
                let decision = goat2_host_ports::connectors::scope::BotScopeEvaluator::precheck_connector_and_account(
                    &record,
                    account,
                    limits.bindings.as_ref(),
                );
                matches!(decision, goat2_host_ports::connectors::scope::ScopeDecision::Allow)
            })
            && SessionScope::opens_server(limits.bindings.as_ref(), server, account)
    }

    /// Sends one message to the server. None when it may not be sent or did not arrive.
    pub(super) async fn post(&self, message: &Value) -> Option<reqwest::Response> {
        tokio::time::timeout(SEND_TIME, self.send(Method::POST, Some(message)))
            .await
            .ok()?
    }

    /// Ends the session the headers name. A server that does not hear it drops the session by itself.
    pub(super) async fn end_session(&self) {
        let _ = tokio::time::timeout(SEND_TIME, self.send(Method::DELETE, None)).await;
    }

    async fn send(&self, method: Method, message: Option<&Value>) -> Option<reqwest::Response> {
        if !self.still_allowed() {
            return None;
        }
        if self.grant.has_forbidden_header
            || self
                .grant
                .headers
                .keys()
                .any(|name| goat2_contracts::is_forbidden_mcp_http_header(name))
        {
            return None;
        }
        // GOAT itself answers for a declarative connector. Its address is no MCP server.
        if !matches!(self.broker.declarative_connector(self.server()), Ok(None)) {
            return None;
        }
        let UpstreamCredential {
            authorization,
            policy,
            ..
        } = self
            .broker
            .upstream_credential(
                self.server(),
                &self.grant.upstream_url,
                self.account_id.as_deref(),
                self.account_id.is_none(),
                self.grant.configured.as_deref(),
                self.needs_no_sign_in,
            )
            .await
            .ok()?;
        let guard = &self.broker.guard;
        let checked = guard.check(&self.grant.upstream_url, policy).await.ok()?;
        let client = guard.streaming_client_for(&checked).ok()?;
        // The credential may have taken a while to renew.
        if !self.still_allowed() {
            return None;
        }
        let mut request = client.request(method, checked.url.clone());
        for (name, value) in &self.grant.headers {
            request = request.header(name.as_str(), value.as_str());
        }
        request = request
            .headers(self.headers.clone())
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json, text/event-stream");
        if let Some(authorization) = authorization {
            request = request.header(header::AUTHORIZATION, authorization);
        }
        if let Some(message) = message {
            request = request.json(message);
        }
        request.send().await.ok()
    }
}
