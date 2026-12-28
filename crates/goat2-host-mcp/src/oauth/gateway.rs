//! The gateway every engine uses to reach an OAuth-connected MCP server:
//! `/mcp/gateway/<server>` on the host's loopback port.
//!
//! A gateway token is minted per (thread, server) when a session starts and is not an MCP grant:
//! `McpHost::grant` never knows it, so it cannot call GOAT's own tools, and it opens exactly one
//! server. Every call re-checks the thread's scope ([super::McpOAuthScope]) and the server's
//! current URL, so taking a server out of a bot's allowlist or editing its URL stops a running
//! session at its next call; so does turning the server off. Requests carrying an `Origin` are refused (browsers never reach
//! this path; `http_guard` refuses them first). Upstream redirects are never followed and their
//! `Location` is not passed back. The upstream bearer is added here and never returned.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::credential::{ConfiguredHeader, UpstreamCredential};
use super::declarative::{Prepared, as_upstream_response};
use super::gateway_transfer::WorkspaceCall;
use super::host_call::HostCall;
use super::message_filter::{EventReader, MessageFilter, event_data, requests_in};
use super::refresh::TokenFailure;
use super::refusal_text::{self, server_label};
use super::replay_gate::{ApprovalRules, ReplayGate, StandingUse};
use super::server_requests::{self, PromptReach, ServerSession, SignInNeed};
use super::session_loss::SecondChance;
use super::tool_lists::{ListOf, LostCall, may_have_arrived};
use super::{McpOAuthBroker, random_token};
use goat2_acp_mcp_bridge::session_recovery;
use goat2_acp_mcp_bridge::tool_catalog::{self, DescribeCall};

/// Prefix of every gateway token.
pub const GATEWAY_TOKEN_PREFIX: &str = "g2gw_";
/// JSON-RPC error code the gateway answers with when the server needs a new sign-in.
pub const GATEWAY_SIGN_IN_ERROR: i64 = -32001;
/// Most live gateway tokens; the oldest is dropped past this.
const MAX_GRANTS: usize = 4096;
/// Largest request body passed upstream (16 MiB).
const MAX_REQUEST_BYTES: usize = 16 * 1024 * 1024;
/// Largest upstream response body streamed back through the gateway (16 MiB).
pub(super) const MAX_GATEWAY_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
/// Longest the gateway reads an answer that is no event stream when the engine sent no request.
const UNAWAITED_ANSWER_TIME: std::time::Duration = std::time::Duration::from_secs(30);
/// Largest auxiliary host-initiated MCP response body (`tools/list`, `get_draft`, approved send: 1 MiB).
pub(super) const MAX_MCP_AUX_RESPONSE_BYTES: usize = 1024 * 1024;

/// Reads a `reqwest::Response` body up to `max_bytes`, failing closed if the upstream exceeds cap.
pub(super) async fn read_bounded_bytes(
    mut resp: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|_| "Failed reading upstream MCP response stream.".to_owned())?
    {
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(format!(
                "Upstream MCP response exceeded {max_bytes}-byte cap."
            ));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// Decodes as much valid UTF-8 prefix as possible from `pending`, leaving any incomplete trailing
/// UTF-8 sequence (1-3 bytes) in `pending` for the next chunk and replacing truly invalid bytes
/// lossily so secret redaction NEVER skips a chunk containing split multi-byte UTF-8.
pub(super) fn drain_utf8_for_redaction(pending: &mut Vec<u8>) -> String {
    let mut out = String::new();
    loop {
        match std::str::from_utf8(pending) {
            Ok(s) => {
                out.push_str(s);
                pending.clear();
                break;
            }
            Err(err) => {
                let valid_len = err.valid_up_to();
                if valid_len > 0 {
                    out.push_str(std::str::from_utf8(&pending[..valid_len]).unwrap_or_default());
                    pending.drain(..valid_len);
                }
                match err.error_len() {
                    Some(invalid_len) => {
                        out.push('\u{FFFD}');
                        pending.drain(..invalid_len);
                    }
                    None => {
                        // Incomplete multi-byte UTF-8 sequence at end of chunk: hold for next chunk.
                        break;
                    }
                }
            }
        }
    }
    out
}
/// The answer without secrets, at most [MAX_GATEWAY_RESPONSE_BYTES], and why it ends early when it does.
async fn redacted_whole(resp: &mut reqwest::Response) -> (String, Option<String>) {
    let mut out = String::new();
    let mut utf8_carry = Vec::new();
    let mut redactor = goat2_secret_redaction::StreamingRedactor::new(256);
    let mut total = 0usize;
    let broken = loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                total = total.saturating_add(chunk.len());
                if total > MAX_GATEWAY_RESPONSE_BYTES {
                    break Some("Upstream response exceeded 16 MiB cap.".to_owned());
                }
                utf8_carry.extend_from_slice(&chunk);
                let decoded = drain_utf8_for_redaction(&mut utf8_carry);
                out.push_str(&redactor.push(&decoded));
            }
            Ok(None) => break None,
            Err(_) => break Some("Failed reading upstream peer proxy stream.".to_owned()),
        }
    };
    out.push_str(&redactor.push(&String::from_utf8_lossy(&utf8_carry)));
    out.push_str(&redactor.finish());
    (out, broken)
}

/// Request headers passed upstream (everything else, including the gateway bearer and any
/// cookie, stays here).
const FORWARD_REQUEST_HEADERS: [&str; 5] = [
    "accept",
    "content-type",
    "mcp-session-id",
    "mcp-protocol-version",
    "last-event-id",
];
/// Response headers passed back.
const FORWARD_RESPONSE_HEADERS: [&str; 3] =
    ["mcp-session-id", "mcp-protocol-version", "cache-control"];

/// What one gateway token opens.
#[derive(Clone)]
pub struct GatewayGrant {
    pub thread_id: String,
    pub server: String,
    /// The server URL when the token was minted; a later URL edit makes the token useless.
    pub upstream_url: String,
    /// The server's other configured headers (never `Authorization`).
    pub headers: BTreeMap<String, String>,
    /// The server's configured `Authorization` header. Only [McpOAuthBroker::upstream_credential] reads it.
    pub(super) configured: Option<Arc<ConfiguredHeader>>,
    /// The server's requests in this session.
    pub(super) session: Arc<ServerSession>,
    /// Large tool lists reach the engine in their short form.
    pub(super) short_lists: bool,
}

impl std::fmt::Debug for GatewayGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GatewayGrant")
            .field("thread_id", &self.thread_id)
            .field("server", &self.server)
            .field("upstream_url", &self.upstream_url)
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// Live gateway tokens, filed by the SHA-256 of the token (the raw token is never kept).
#[derive(Default)]
pub(crate) struct GatewayGrants {
    by_hash: HashMap<[u8; 32], GatewayGrant>,
    by_key: HashMap<(String, String), [u8; 32]>,
    order: VecDeque<[u8; 32]>,
}

fn token_hash(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

impl GatewayGrants {
    fn insert(&mut self, token_hash: [u8; 32], grant: GatewayGrant) {
        let key = (grant.thread_id.clone(), grant.server.clone());
        if let Some(old) = self.by_key.insert(key, token_hash) {
            self.by_hash.remove(&old);
            self.order.retain(|h| h != &old);
        }
        self.by_hash.insert(token_hash, grant);
        self.order.push_back(token_hash);
        while self.order.len() > MAX_GRANTS {
            if let Some(oldest) = self.order.pop_front()
                && let Some(g) = self.by_hash.remove(&oldest)
            {
                self.by_key.remove(&(g.thread_id, g.server));
            }
        }
    }

    fn retain(&mut self, keep: impl Fn(&GatewayGrant) -> bool) {
        let gone: Vec<[u8; 32]> = self
            .by_hash
            .iter()
            .filter(|(_, g)| !keep(g))
            .map(|(h, _)| *h)
            .collect();
        for h in gone {
            if let Some(g) = self.by_hash.remove(&h) {
                self.by_key.remove(&(g.thread_id, g.server));
            }
            self.order.retain(|o| o != &h);
        }
    }
}

impl McpOAuthBroker {
    /// Mints the gateway token for (thread, server), replacing that pair's previous one.
    pub fn mint_gateway_token(
        &self,
        thread_id: &str,
        server: &str,
        upstream_url: &str,
        headers: &BTreeMap<String, String>,
    ) -> String {
        self.mint_session_token(thread_id, server, upstream_url, headers, false)
    }

    /// [Self::mint_gateway_token], with short_lists for an engine that puts every listed tool into its prompt.
    pub(super) fn mint_session_token(
        &self,
        thread_id: &str,
        server: &str,
        upstream_url: &str,
        headers: &BTreeMap<String, String>,
        short_lists: bool,
    ) -> String {
        let token = format!("{GATEWAY_TOKEN_PREFIX}{}", random_token());
        let configured = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
            .map(|(_, v)| ConfiguredHeader::new(upstream_url, v));
        let headers = headers
            .iter()
            .filter(|(k, _)| !k.eq_ignore_ascii_case("authorization"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        self.grants
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                token_hash(&token),
                GatewayGrant {
                    thread_id: thread_id.to_owned(),
                    server: server.to_owned(),
                    upstream_url: upstream_url.to_owned(),
                    headers,
                    configured,
                    session: Arc::default(),
                    short_lists,
                },
            );
        token
    }

    /// The configured header held by the live session of `thread_id` on `server`.
    fn session_header(&self, thread_id: &str, server: &str) -> Option<Arc<ConfiguredHeader>> {
        let grants = self.grants.lock().unwrap_or_else(|e| e.into_inner());
        let hash = grants
            .by_key
            .get(&(thread_id.to_owned(), server.to_owned()))?;
        grants.by_hash.get(hash)?.configured.clone()
    }

    /// Whether the token of this session still opens the gateway.
    pub(super) fn is_live(&self, grant: &GatewayGrant) -> bool {
        let grants = self.grants.lock().unwrap_or_else(|e| e.into_inner());
        grants
            .by_key
            .get(&(grant.thread_id.clone(), grant.server.clone()))
            .and_then(|hash| grants.by_hash.get(hash))
            .is_some_and(|live| Arc::ptr_eq(&live.session, &grant.session))
    }

    /// Drops every gateway token of a thread (its MCP grants were revoked).
    pub fn revoke_thread(&self, thread_id: &str) {
        self.grants
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|g| g.thread_id != thread_id);
    }

    pub(crate) fn drop_server_grants(&self, server: &str) {
        self.grants
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|g| g.server != server);
    }

    /// Queries live upstream `tools/list` for a managed connector using the verified account token,
    /// parses `ToolSurfaceDescriptor`s (including `readOnlyHint`, `destructiveHint`, and
    /// `inputSchema` SHA-256), and records them via `ConnectorService::record_observed_tools`.
    /// This populates `tool_meta_cache` for `ReadOnly` bots and performs the verified transition
    /// into `Connected` (or `NeedsReconsent` on surface widening) (P1-7).
    pub(crate) async fn verify_and_sync_connector_surface(
        &self,
        server: &str,
        account_id: Option<&str>,
        allow_legacy_fallback: bool,
        configured: Option<&ConfiguredHeader>,
    ) -> Result<usize, String> {
        use sha2::{Digest, Sha256};

        if let Some(verified) = self
            .verify_declarative_surface(server, account_id, allow_legacy_fallback)
            .await
        {
            return verified;
        }
        let Some(svc) = self.connectors_service() else {
            return Err("Connector service unavailable.".to_owned());
        };
        let shown = server_label(server);
        let settings = self.settings.get();
        let upstream_url = match settings.mcp_servers.get(server) {
            Some(goat2_contracts::McpServerConfig::Http { url, .. }) => url.clone(),
            _ => return Err(format!("MCP server '{shown}' is not configured as HTTP.")),
        };
        let is_non_oauth_managed = svc.registry.get(server).is_some_and(|rec| {
            matches!(
                rec.spec,
                goat2_contracts::ConnectorTierSpec::Mcp {
                    oauth_supported: false,
                    ..
                }
            )
        });
        let UpstreamCredential {
            authorization,
            policy,
            ..
        } = self
            .upstream_credential(
                server,
                &upstream_url,
                account_id,
                allow_legacy_fallback,
                configured,
                is_non_oauth_managed,
            )
            .await
            .map_err(|e| e.message().to_owned())?;
        let checked = self
            .guard
            .check(&upstream_url, policy)
            .await
            .map_err(|_| format!("Upstream address for '{shown}' refused by net guard."))?;
        let client = self
            .guard
            .streaming_client_for(&checked)
            .map_err(|_| format!("Could not build upstream client for '{shown}'."))?;
        let mut val = tokio::time::timeout(
            super::tools_list::DEADLINE,
            super::tools_list::fetch(
                &client,
                &checked.url,
                &shown,
                &authorization.unwrap_or_default(),
            ),
        )
        .await
        .map_err(|_| format!("'{shown}' did not list its tools in time."))??;
        let list_of = ListOf {
            server,
            account_id,
            url: &upstream_url,
        };
        if let Some(result) = val.get_mut("result") {
            self.ingest_tools(list_of, result, true);
        }
        let Some(tools_arr) = val.pointer("/result/tools").and_then(Value::as_array) else {
            return Err("Upstream tools/list response missing result.tools array.".to_owned());
        };
        let mut descriptors = Vec::with_capacity(tools_arr.len());
        let mut billable_tools = Vec::new();
        for t in tools_arr {
            let Some(name) = t.get("name").and_then(Value::as_str) else {
                continue;
            };
            let ann = t.get("annotations");
            let read_only_hint = ann
                .and_then(|a| a.get("readOnlyHint"))
                .and_then(Value::as_bool);
            let destructive_hint = ann
                .and_then(|a| a.get("destructiveHint"))
                .and_then(Value::as_bool);
            if goat2_host_ports::connectors::policy::ExternalSendLabeler::is_marked_credit_or_billable_spend(
                ann,
                Some(t),
            ) {
                billable_tools.push(name.to_owned());
            }
            let schema_bytes = t
                .get("inputSchema")
                .and_then(|s| serde_json::to_vec(s).ok())
                .unwrap_or_default();
            let mut hasher = Sha256::new();
            hasher.update(&schema_bytes);
            let digest: String = hasher
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            descriptors.push(
                goat2_host_ports::connectors::registry::ToolSurfaceDescriptor {
                    name: name.to_owned(),
                    read_only_hint,
                    destructive_hint,
                    schema_digest: format!("sha256:{digest}"),
                },
            );
        }
        let host_entry = url::Url::parse(&upstream_url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_else(|| "unknown".to_owned());
        let count = descriptors.len();
        svc.record_observed_tools_with_billable_for_account(
            server,
            account_id,
            &descriptors,
            billable_tools,
            &[host_entry],
        )
        .map_err(|e| e.to_string())?;
        Ok(count)
    }

    fn verified_settings_http_url(
        &self,
        server: &str,
        upstream_url: &str,
    ) -> Result<String, String> {
        let settings = self.settings.get();
        let settings_url = match settings.mcp_servers.get(server) {
            Some(goat2_contracts::McpServerConfig::Http {
                enabled: true, url, ..
            }) => url.clone(),
            _ => {
                return Err(format!(
                    "MCP server '{server}' is disabled or not configured as HTTP in settings."
                ));
            }
        };
        if settings_url != upstream_url {
            return Err(format!(
                "connector_url_mismatch: registry URL for '{server}' does not match configured MCP settings URL."
            ));
        }
        Ok(settings_url)
    }

    /// Resolves a live upstream Gmail draft for a Pen 2 executing peer through this broker + NetGuard,
    /// enforcing the exact same authoritative `settings.mcp_servers` URL binding before any token is used.
    pub async fn resolve_peer_draft(
        &self,
        server: &str,
        account_id: Option<&str>,
        allow_legacy_fallback: bool,
        upstream_url: &str,
        draft_id: &str,
        mailbox: Option<&str>,
    ) -> Option<Value> {
        let settings_url = self.verified_settings_http_url(server, upstream_url).ok()?;
        resolve_upstream_draft_for_url(
            self,
            &settings_url,
            server,
            account_id,
            allow_legacy_fallback,
            None,
            DraftRef { draft_id, mailbox },
        )
        .await
    }

    /// Forwards a Pen 2 remote MCP proxy call through this broker's OAuth token store + NetGuard
    /// with UTF-8-safe streaming 3-form redaction and a 16 MiB cap (zero raw tokens leave peer).
    pub async fn forward_peer_mcp_call(
        &self,
        server: &str,
        account_id: Option<&str>,
        allow_legacy_fallback: bool,
        is_non_oauth_managed: bool,
        upstream_url: &str,
        payload: &Value,
    ) -> Result<(u16, Vec<u8>), String> {
        // P1-6: Bind execution URL strictly to the authoritative `settings.mcp_servers` HTTP URL
        // matching the OAuth token resource, refusing any registry/settings URL mismatch fail-closed.
        let settings_url = self.verified_settings_http_url(server, upstream_url)?;
        let list_of = ListOf {
            server,
            account_id,
            url: &settings_url,
        };
        let mut payload = payload.clone();
        self.strip_internal_arguments(list_of, &mut payload);
        let payload = &payload;
        if let Some(refused) = self.refused_calls(list_of, payload) {
            return Ok((200, refused.body()?.to_string().into_bytes()));
        }
        let lost = self.lost_call(list_of, Some(payload));
        // This machine holds no session of the calling thread, so a server with its own header is refused.
        let UpstreamCredential {
            authorization,
            token,
            policy,
            ..
        } = self
            .upstream_credential(
                server,
                &settings_url,
                account_id,
                allow_legacy_fallback,
                None,
                is_non_oauth_managed,
            )
            .await
            .map_err(|e| e.message().to_owned())?;
        if let Some(answer) = self
            .declarative_peer_call(server, token.as_deref(), payload)
            .await
        {
            return answer;
        }
        let checked = self
            .guard
            .check(&settings_url, policy)
            .await
            .map_err(|_| format!("Upstream address for '{server}' refused by net guard."))?;
        let client = self
            .guard
            .streaming_client_for(&checked)
            .map_err(|_| format!("Could not build upstream client for '{server}'."))?;
        let mut req = client
            .post(checked.url.clone())
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json, text/event-stream")
            .json(payload);
        if let Some(authorization) = authorization {
            req = req.header(header::AUTHORIZATION, authorization);
        }
        let mut resp = match (req.send().await, &lost) {
            (Ok(resp), _) => resp,
            (Err(error), Some(lost)) if may_have_arrived(&error) => {
                return Ok((200, lost.body()?.to_string().into_bytes()));
            }
            (Err(_), _) => return Err(format!("Could not reach upstream MCP server '{server}'.")),
        };
        let status = resp.status().as_u16();
        let (text, broken) = redacted_whole(&mut resp).await;
        if let Some(lost) = lost.filter(|_| (200..300).contains(&status))
            && let Some(body) = lost.complete(&text)?
        {
            return Ok((200, body.to_string().into_bytes()));
        }
        match broken {
            Some(why) => Err(why),
            None => Ok((status, text.into_bytes())),
        }
    }

    /// Dispatches a human-approved Draft-to-Send envelope ONCE directly to the configured upstream
    /// MCP server after re-checking:
    /// - P1-3: live thread scope, live connector enabled/Connected state, live account registration,
    ///   live `BotConnectorBindings` (same `policy_version` + `BotScopeEvaluator` allow), and strict
    ///   `allow_legacy_fallback = !dispatch.explicit_account` (no silent default-token fallback).
    /// - P1-2: if `draft_id` is set, re-fetches the live draft from upstream and verifies its
    ///   `effective_payload_hash` still matches `dispatch.effective_payload_hash` (TOCTOU guard).
    /// - P1-4: requires HTTP 2xx + valid JSON + no JSON-RPC `error` + not `result.isError == true`.
    ///
    /// Never retries on 401 so an approved send can never execute more than once.
    pub async fn execute_approved_draft_send(
        &self,
        dispatch: &goat2_host_ports::connectors::PendingDraftSendDispatch,
    ) -> Result<Value, String> {
        let server = dispatch.server.as_str();
        let account_id = dispatch.account_id.as_deref();
        // P1-3: Re-check live scope, connector state, account registration, and bot policy.
        if !self.scope_allows(&dispatch.thread_id, server) {
            return Err(format!(
                "Thread scope no longer permits connector '{server}'."
            ));
        }
        let parsed_body: Value = serde_json::from_slice(&dispatch.body_bytes)
            .map_err(|_| "Stored Draft-to-Send payload is not valid JSON.".to_owned())?;
        let _changes = self.hold_connector_changes(server, &parsed_body).await;
        if let Some(svc) = self.connectors_service() {
            let Some(rec) = svc.registry.get(server) else {
                return Err(format!("Connector '{server}' is no longer installed."));
            };
            if !rec.enabled
                || rec.onboarding_state != goat2_contracts::ConnectorOnboardingState::Connected
            {
                return Err(format!(
                    "Connector '{server}' is disabled or requires re-consent before sending."
                ));
            }
            // P1-3: Always validate named account registration even if the last account was removed.
            if let Some(req_acct) = account_id
                && !rec.accounts.iter().any(|a| a.id == req_acct)
            {
                return Err(format!(
                    "Account '{req_acct}' is no longer registered on connector '{server}'."
                ));
            }
            let live_bindings = self.bot_bindings_for(&dispatch.thread_id);
            let live_policy_version = live_bindings
                .as_ref()
                .map(|b| b.policy_version)
                .unwrap_or(0);
            if live_policy_version != dispatch.policy_version {
                return Err(
                    "Bot connector policy changed after preview; re-approval is required."
                        .to_owned(),
                );
            }
            let tool_meta = svc.cached_tool_meta_for_account(server, account_id);
            if let goat2_host_ports::connectors::scope::ScopeDecision::Deny { message, .. } =
                goat2_host_ports::connectors::scope::BotScopeEvaluator::evaluate_jsonrpc_body(
                    &rec,
                    account_id,
                    live_bindings.as_ref(),
                    &tool_meta,
                    &parsed_body,
                )
            {
                return Err(message);
            }
        }
        let settings = self.settings.get();
        let upstream_url = match settings.mcp_servers.get(server) {
            Some(goat2_contracts::McpServerConfig::Http {
                enabled: true, url, ..
            }) => url.clone(),
            _ => {
                return Err(format!(
                    "MCP server '{server}' is disabled or not configured as HTTP."
                ));
            }
        };
        // P1-3: Never fall back to a server-only default token whenever ANY named account is selected
        // (whether explicit header or implicit default account).
        let allow_legacy_fallback = account_id.is_none();
        let configured = self.session_header(&dispatch.thread_id, server);
        let UpstreamCredential {
            authorization,
            token,
            policy,
            ..
        } = self
            .upstream_credential(
                server,
                &upstream_url,
                account_id,
                allow_legacy_fallback,
                configured.as_deref(),
                false,
            )
            .await
            .map_err(|e| e.message().to_owned())?;
        // P1-2: Mutable draft TOCTOU re-check immediately before dispatch.
        if let Some(ref did) = dispatch.draft_id {
            let live_draft = resolve_upstream_draft_for_url(
                self,
                &upstream_url,
                server,
                account_id,
                allow_legacy_fallback,
                configured.as_deref(),
                DraftRef {
                    draft_id: did,
                    mailbox: parsed_body
                        .pointer("/params/arguments/mailbox")
                        .and_then(Value::as_str),
                },
            )
            .await
            .ok_or_else(|| {
                format!("Draft '{did}' could not be re-verified before send; aborting.")
            })?;
            let args = parsed_body
                .pointer("/params/arguments")
                .unwrap_or(&Value::Null);
            let acct_label = account_id.unwrap_or("default");
            let current = goat2_host_ports::connectors::ConnectorService::build_effective_email_payload_verified(
                server,
                acct_label,
                &dispatch.tool_name,
                args,
                Some(&live_draft),
                dispatch.policy_version,
            )
            .map_err(|e| e.to_string())?;
            if current.effective_payload_hash() != dispatch.effective_payload_hash {
                return Err(
                    "Draft contents changed after approval; refusing to send mutated draft."
                        .to_owned(),
                );
            }
        }
        let Some(expected_id) = parsed_body.get("id").filter(|v| !v.is_null()) else {
            return Err("Draft-to-Send request missing non-null JSON-RPC id.".to_owned());
        };
        if let Some(sent) = self
            .declarative_send(server, token.as_deref(), &parsed_body)
            .await
        {
            return sent;
        }
        let checked = self
            .guard
            .check(&upstream_url, policy)
            .await
            .map_err(|_| format!("Upstream address for '{server}' refused by net guard."))?;
        let client = self
            .guard
            .streaming_client_for(&checked)
            .map_err(|_| format!("Could not build upstream client for '{server}'."))?;
        if Self::renamed_google_server(server, &upstream_url).is_some() {
            return Err(format!(
                "'{server}' is a renamed Google connector, so this was not sent."
            ));
        }
        self.record_google_access(server, &dispatch.thread_id)
            .map_err(|_| "GOAT could not record this send, so it was not sent.".to_owned())?;
        let req = client
            .post(checked.url.clone())
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json")
            .header(header::AUTHORIZATION, authorization.unwrap_or_default())
            .body(dispatch.body_bytes.clone());
        let unknown = || {
            format!(
                "unknown_outcome: '{server}' ended the connection before it answered. The message may have been sent and was not sent again. Check it before you approve another one."
            )
        };
        let resp = req.send().await.map_err(|error| {
            if may_have_arrived(&error) {
                unknown()
            } else {
                format!("Could not reach upstream MCP server '{server}'.")
            }
        })?;
        let status = resp.status();
        let bytes = read_bounded_bytes(resp, MAX_MCP_AUX_RESPONSE_BYTES)
            .await
            .map_err(|_| unknown())?;
        let text = String::from_utf8_lossy(&bytes);
        let redacted = goat2_secret_redaction::redact_text(&text);
        if !status.is_success() {
            return Err(format!(
                "Upstream MCP server returned HTTP {}.",
                status.as_u16()
            ));
        }
        // P1-4: Strictly require JSON-RPC 2.0 + matching request `id` + non-null `result` + no
        // `error` + not `result.isError == true` (reject `{}` or mismatched-id responses!).
        let parsed: Value = serde_json::from_str(&redacted)
            .map_err(|_| "Upstream MCP server returned a non-JSON response.".to_owned())?;
        if parsed.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Err("Upstream MCP server response missing jsonrpc='2.0'.".to_owned());
        }
        if parsed.get("id") != Some(expected_id) {
            return Err(
                "Upstream MCP server response id did not match Draft-to-Send request id."
                    .to_owned(),
            );
        }
        if parsed.get("error").is_some() {
            return Err(
                "Upstream MCP server returned a JSON-RPC error for Draft-to-Send.".to_owned(),
            );
        }
        if parsed.get("result").is_none_or(Value::is_null) {
            return Err(
                "Upstream MCP server response missing non-null result for Draft-to-Send."
                    .to_owned(),
            );
        }
        if parsed.pointer("/result/isError") == Some(&Value::Bool(true)) {
            return Err("Upstream MCP tool reported isError=true for Draft-to-Send.".to_owned());
        }
        Ok(parsed)
    }

    fn gateway_grant(&self, token: &str) -> Option<GatewayGrant> {
        if !token.starts_with(GATEWAY_TOKEN_PREFIX) {
            return None;
        }
        self.grants
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .by_hash
            .get(&token_hash(token))
            .cloned()
    }
}

/// The `/mcp/gateway/{server}` router. The host merges it beside the MCP router, under
/// `http_guard`.
pub fn gateway_router(broker: Arc<McpOAuthBroker>) -> Router {
    let _ = broker.shared.set(Arc::downgrade(&broker));
    Router::new()
        .route("/mcp/gateway/{server}", axum::routing::any(serve_gateway))
        .with_state(broker)
}

pub(super) fn refusal(status: StatusCode, error: &'static str, message: String) -> Response {
    let mut resp = (
        status,
        axum::Json(refusal_text::with_message(
            json!({"error": error}),
            &message,
        )),
    )
        .into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

fn sign_in_message(server: &str) -> String {
    let server = server_label(server);
    format!(
        "The MCP server '{server}' needs you to sign in again: open GOAT Settings > Skills & MCP and choose Sign in for '{server}'."
    )
}

/// Marks an answer that asks for a sign-in, so the thread shows the card for it.
#[derive(Clone)]
struct AsksSignIn {
    account_id: Option<String>,
    missing_scope: bool,
}

/// A JSON-RPC error for the request's id (or every id in a batch) when present, else 401.
fn sign_in_required_with_challenge(
    server: &str,
    account_id: Option<&str>,
    body: &[u8],
    reason: &'static str,
    message: String,
    challenge: Option<&super::challenge::McpOAuthChallenge>,
) -> Response {
    let shown = server_label(server);
    let server = &*shown;
    let action = challenge
        .map(|c| c.reauth_action(server, account_id))
        .unwrap_or_else(|| super::challenge::McpOAuthReauthAction::sign_in(server, account_id));
    let mut resp =
        gateway_auth_error_response(server, body, reason, message, Some(action), challenge);
    resp.extensions_mut().insert(AsksSignIn {
        account_id: account_id.map(str::to_owned),
        missing_scope: challenge.is_some_and(|c| c.is_insufficient_scope()),
    });
    resp
}

/// Largest message of a sign-in error, which leaves room for the action beside it.
const MAX_SIGN_IN_MESSAGE_BYTES: usize = 256;
/// Largest request id that counts for the size of the answer. A longer one is the caller's own and goes back as it came.
const MAX_COUNTED_ID_BYTES: usize = 64;

/// The fields a sign-in error can do without, the most dispensable first. Settings reads the whole challenge from the
/// broker, and the hint follows from the error code.
const OPTIONAL_CHALLENGE_FIELDS: [&str; 5] = [
    "errorDescription",
    "realm",
    "resourceMetadata",
    "scopes",
    "error",
];
const OPTIONAL_ACTION_FIELDS: [&str; 3] = ["resourceMetadata", "requiredScopes", "error"];

/// `body` within the size limit, with the sign-in fields at `data` and the message in `message_in`.
fn bounded_sign_in_error(body: Value, message_in: &str, data: &str) -> Value {
    let (challenge, action) = (format!("{data}/challenge"), format!("{data}/action"));
    let mut optional: Vec<(&str, &str)> = OPTIONAL_CHALLENGE_FIELDS
        .iter()
        .map(|key| (challenge.as_str(), *key))
        .collect();
    optional.push((data, "hint"));
    optional.extend(OPTIONAL_ACTION_FIELDS.map(|key| (action.as_str(), key)));
    optional.push((data, "challenge"));
    refusal_text::within_limit(body, message_in, &optional)
}

fn gateway_auth_error_response(
    server: &str,
    body: &[u8],
    reason: &'static str,
    message: String,
    action: Option<super::challenge::McpOAuthReauthAction>,
    challenge: Option<&super::challenge::McpOAuthChallenge>,
) -> Response {
    let server = &*server_label(server);
    let message = refusal_text::plain(&message, MAX_SIGN_IN_MESSAGE_BYTES);
    let hint = goat2_host_ports::connectors::health::ConnectorHintEngine::classify_error_message(
        server,
        Some(GATEWAY_SIGN_IN_ERROR),
        &message,
    );
    let mut data = json!({
        "reason": reason,
        "server": server,
        "hint": hint,
    });
    if let Some(obj) = data.as_object_mut() {
        if let Some(ref action) = action {
            obj.insert("action".into(), json!(action));
        }
        if let Some(challenge) = challenge {
            obj.insert("challenge".into(), json!(challenge));
        }
    }
    let make_err = |id: Value| {
        let counted = id.to_string().len() <= MAX_COUNTED_ID_BYTES;
        let mut answer = bounded_sign_in_error(
            json!({
                "jsonrpc": "2.0",
                "id": if counted { id.clone() } else { Value::Null },
                "error": {
                    "code": GATEWAY_SIGN_IN_ERROR,
                    "message": message,
                    "data": data,
                }
            }),
            "/error",
            "/error/data",
        );
        answer["id"] = id;
        answer
    };
    if let Ok(parsed) = serde_json::from_slice::<Value>(body) {
        if let Some(arr) = parsed.as_array() {
            let responses: Vec<Value> = arr
                .iter()
                .filter_map(|item| item.get("id").filter(|id| !id.is_null()).cloned())
                .map(make_err)
                .collect();
            if !responses.is_empty() {
                let mut resp =
                    (StatusCode::OK, axum::Json(Value::Array(responses))).into_response();
                resp.headers_mut()
                    .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                return resp;
            }
        } else if let Some(id) = parsed.get("id").filter(|id| !id.is_null()).cloned() {
            let mut resp = (StatusCode::OK, axum::Json(make_err(id))).into_response();
            resp.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            return resp;
        }
    }
    let mut body_json = json!({
        "error": reason,
        "message": message,
    });
    if let Some(obj) = body_json.as_object_mut() {
        if let Some(action) = action {
            obj.insert("action".into(), json!(action));
        }
        if let Some(challenge) = challenge {
            obj.insert("challenge".into(), json!(challenge));
        }
    }
    let body_json = bounded_sign_in_error(body_json, "", "");
    let mut resp = (StatusCode::UNAUTHORIZED, axum::Json(body_json)).into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

fn sign_in_required_with_reason(
    server: &str,
    body: &[u8],
    reason: &'static str,
    message: String,
) -> Response {
    gateway_auth_error_response(server, body, reason, message, None, None)
}

/// What to do comes before the scopes, because a long list of them is cut.
fn insufficient_scope_message(server: &str, scopes: &[String]) -> String {
    let server = server_label(server);
    let todo = format!(
        "The MCP server '{server}' needs more OAuth permissions for this tool. Sign in again for '{server}' in GOAT Settings > Skills & MCP, then retry."
    );
    if scopes.is_empty() {
        todo
    } else {
        format!("{todo} Scopes: {}", scopes.join(" "))
    }
}

fn sign_in_required(server: &str, account_id: Option<&str>, body: &[u8]) -> Response {
    sign_in_required_with_challenge(
        server,
        account_id,
        body,
        "mcp_oauth_sign_in_required",
        sign_in_message(server),
        None,
    )
}

pub(super) fn access_not_recorded(server: &str, error: &str) -> Response {
    tracing::warn!(%server, %error, "a connector request was refused: its access entry failed");
    refusal(
        StatusCode::SERVICE_UNAVAILABLE,
        "connector_access_not_recorded",
        "GOAT could not record this connector request, so it was not sent. Try again.".into(),
    )
}

/// The sign-in could not be renewed for now. It is kept, so this asks to try again and not to sign in.
fn refresh_unavailable(server: &str) -> Response {
    refusal(
        StatusCode::SERVICE_UNAVAILABLE,
        "mcp_oauth_refresh_unavailable",
        format!(
            "The access to the MCP server '{}' could not be renewed right now. Try again in a moment.",
            server_label(server)
        ),
    )
}

/// Whether a server that ignores the case of keys could read another method or tool in `item` than GOAT does.
fn has_misspelled_call_key(item: &Value) -> bool {
    let misspelled = |object: Option<&Value>, keys: &[&str]| {
        object.and_then(Value::as_object).is_some_and(|fields| {
            fields.keys().any(|field| {
                keys.iter()
                    .any(|key| field.eq_ignore_ascii_case(key) && field != key)
            })
        })
    };
    misspelled(Some(item), &["method", "params"]) || misspelled(item.get("params"), &["name"])
}

/// [handle_gateway], and the sign-in card for an answer that asks for one.
async fn serve_gateway(
    State(broker): State<Arc<McpOAuthBroker>>,
    Path(server): Path<String>,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let grant = bearer_grant(&broker, &headers);
    let engine_session = headers.get("mcp-session-id").cloned();
    let mut resp = handle_gateway(&broker, &server, method, headers, body).await;
    if let (Some(grant), Some(engine)) = (&grant, &engine_session) {
        let sessions = &grant.session.upstream;
        sessions.route_back(engine, resp.headers_mut());
    }
    if let (Some(grant), Some(asks)) = (grant, resp.extensions_mut().remove::<AsksSignIn>()) {
        broker.sign_in_needed(SignInNeed {
            thread_id: grant.thread_id,
            server: grant.server,
            account_id: asks.account_id,
            missing_scope: asks.missing_scope,
        });
    }
    resp
}

fn bearer_grant(broker: &McpOAuthBroker, headers: &HeaderMap) -> Option<GatewayGrant> {
    let token = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    broker.gateway_grant(token.strip_prefix("Bearer ")?)
}

async fn handle_gateway(
    broker: &Arc<McpOAuthBroker>,
    server: &str,
    method: Method,
    mut headers: HeaderMap,
    body: Body,
) -> Response {
    let server = server.to_owned();
    if headers.contains_key(header::ORIGIN) {
        return refusal(
            StatusCode::FORBIDDEN,
            "origin_refused",
            "Browsers cannot use the MCP gateway.".into(),
        );
    }
    if !matches!(method, Method::POST | Method::GET | Method::DELETE) {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let Some(grant) = bearer_grant(broker, &headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if grant.server != server {
        return refusal(
            StatusCode::FORBIDDEN,
            "mcp_gateway_wrong_server",
            "This token does not open that server.".into(),
        );
    }
    let shown = server_label(&server);
    let Some(limits) = broker.limits_for(&grant.thread_id, &server) else {
        return refusal(
            StatusCode::FORBIDDEN,
            "mcp_oauth_scope_denied",
            format!("This thread may not use the MCP server '{shown}'."),
        );
    };
    let settings = broker.settings.get();
    if matches!(
        settings.mcp_servers.get(&server),
        Some(goat2_contracts::McpServerConfig::Http { enabled: false, .. })
    ) {
        return refusal(
            StatusCode::FORBIDDEN,
            "mcp_gateway_server_disabled",
            format!("The MCP server '{shown}' is turned off in GOAT Settings."),
        );
    }
    if McpOAuthBroker::http_url(&settings, &server).as_deref() != Some(grant.upstream_url.as_str())
    {
        return refusal(
            StatusCode::FORBIDDEN,
            "mcp_gateway_server_changed",
            format!(
                "The MCP server '{shown}' changed since this session started; start a new turn."
            ),
        );
    }
    if let Some(id) = McpOAuthBroker::renamed_google_server(&server, &grant.upstream_url) {
        return refusal(
            StatusCode::FORBIDDEN,
            "google_connector_renamed",
            format!(
                "'{shown}' is Google's '{id}' server under another name. Install '{id}' from GOAT's connector catalogue instead."
            ),
        );
    }
    let Ok(mut body) = axum::body::to_bytes(body, MAX_REQUEST_BYTES).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    // D5 & fail-whole JSON-RPC batch enforcement BEFORE any upstream dispatch.
    // Fail closed on malformed JSON for POST or non-empty request bodies (never skip policy!).
    let mut parsed_json: Option<Value> = if body.is_empty() && method != Method::POST {
        None
    } else {
        match serde_json::from_slice::<Value>(&body) {
            Ok(v @ (Value::Object(_) | Value::Array(_))) => Some(v),
            _ => {
                return refusal(
                    StatusCode::BAD_REQUEST,
                    "invalid_json_rpc",
                    "MCP gateway request body must be a valid JSON-RPC object or batch array."
                        .to_owned(),
                );
            }
        }
    };
    let session = grant.session.clone();
    // From here on the headers name the server's session, which may be a newer one than the engine's.
    let engine_session = if method == Method::DELETE {
        session.upstream.end(&mut headers);
        None
    } else {
        session.upstream.route(&mut headers)
    };
    // What the engine answers to a request of the server. Only one the gateway handed on has an answer.
    let answers = match &parsed_json {
        Some(Value::Array(items)) => items.iter().any(server_requests::is_answer),
        Some(message) => server_requests::is_answer(message),
        None => false,
    };
    if answers
        && !parsed_json
            .as_ref()
            .is_some_and(|message| server_requests::admit_answer(&session, message))
    {
        return refusal(
            StatusCode::BAD_REQUEST,
            "mcp_gateway_unexpected_answer",
            format!("'{shown}' has no open request with this id for the agent to answer."),
        );
    }
    // A goat_describe_tools call is a new tools/list request from here on, so every check and the sign-in apply to that.
    let mut described: Option<(Value, DescribeCall)> = None;
    if grant.short_lists && !session.describe_name_taken() {
        match &parsed_json {
            Some(Value::Array(items))
                if items
                    .iter()
                    .any(|i| tool_catalog::describe_call(i).is_some()) =>
            {
                return refusal(
                    StatusCode::BAD_REQUEST,
                    "invalid_json_rpc",
                    format!("Call '{}' on its own.", tool_catalog::DESCRIBE_TOOL),
                );
            }
            Some(message) => {
                described = tool_catalog::describe_call(message)
                    .and_then(|call| Some((message.get("id")?.clone(), call)));
            }
            None => {}
        }
    }
    if let Some((id, _)) = &described {
        parsed_json = Some(json!({"jsonrpc": "2.0", "id": id, "method": "tools/list"}));
    }
    if let Some(message) = parsed_json
        .as_mut()
        .filter(|m| m.get("method").and_then(Value::as_str) == Some("initialize"))
    {
        let prompts = broker.thread_prompts();
        let reach = prompts.map_or(PromptReach::Never, |p| p.reach(&grant.thread_id));
        server_requests::offer_capabilities(
            message,
            reach,
            prompts.is_some_and(|p| p.can_complete(&grant.thread_id, &server)),
        );
        body = Bytes::from(message.to_string());
    } else if (answers || described.is_some())
        && let Some(message) = &parsed_json
    {
        body = Bytes::from(message.to_string());
    }
    let requested_account = headers
        .get("x-goat-connector-account")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if requested_account
        .as_deref()
        .is_some_and(|id| !goat2_contracts::is_valid_connector_account_id(id))
    {
        return refusal(
            StatusCode::FORBIDDEN,
            "unknown_connector_account",
            format!("That is not an account of the MCP server '{shown}'."),
        );
    }
    let explicit_account_header = requested_account.is_some();
    let bot_bindings = limits.bindings;
    let policy_version = bot_bindings.as_ref().map(|b| b.policy_version).unwrap_or(0);
    // Resolve the single authoritative `(active_account, allow_legacy_fallback)` ONCE BEFORE
    // scope, D5, surface verification, and upstream token load so they can NEVER diverge.
    let active_account: Option<String> = if let Some(svc) = broker.connectors_service()
        && let Some(rec) = svc.registry.get(&server)
    {
        if let Some(ref req_acct) = requested_account
            && !rec.accounts.iter().any(|a| a.id == *req_acct)
        {
            return refusal(
                StatusCode::FORBIDDEN,
                "unknown_connector_account",
                format!("Account '{req_acct}' is not registered on connector '{shown}'."),
            );
        }
        requested_account.clone().or_else(|| {
            rec.accounts
                .iter()
                .find(|a| a.is_default)
                .or_else(|| rec.accounts.first())
                .map(|a| a.id.clone())
        })
    } else {
        requested_account.clone()
    };
    let allow_legacy_fallback = active_account.is_none();
    // P1-4: Fail closed if ConnectorService failed to initialize at startup.
    if broker.connectors_service().is_none() && broker.connectors_init_failed() {
        return refusal(
            StatusCode::SERVICE_UNAVAILABLE,
            "connectors_unavailable",
            "Connector policy runtime failed to initialize; refusing external MCP call fail-closed."
                .to_owned(),
        );
    }
    // P1-9: Pre-check connector enabled/consent state, Off scope, AND allowed_accounts BEFORE any
    // lazy upstream `tools/list` call AND on bodyless GET/DELETE requests too!
    if let Some(svc) = broker.connectors_service()
        && let Some(rec) = svc.registry.get(&server)
        && let goat2_host_ports::connectors::scope::ScopeDecision::Deny { code, message } =
            goat2_host_ports::connectors::scope::BotScopeEvaluator::precheck_connector_and_account(
                &rec,
                active_account.as_deref(),
                bot_bindings.as_ref(),
            )
    {
        return refusal(StatusCode::FORBIDDEN, code, message);
    }
    // The check above covers registered connectors. The bot's limits hold for any other server too, on every request.
    if !goat2_contracts::SessionScope::opens_server(
        bot_bindings.as_ref(),
        &server,
        active_account.as_deref(),
    ) {
        return refusal(
            StatusCode::FORBIDDEN,
            "connector_scope_off",
            format!("This bot may not use the MCP server '{shown}' with this account."),
        );
    }
    let list_of = ListOf {
        server: &server,
        account_id: active_account.as_deref(),
        url: &grant.upstream_url,
    };
    // Before anything reads the arguments, so that what is checked and approved is what is sent.
    if let Some(message) = parsed_json.as_mut()
        && broker.strip_internal_arguments(list_of, message)
    {
        body = Bytes::from(message.to_string());
    }
    let catalog_preset_id: Option<String> = broker
        .connectors_service()
        .and_then(|svc| svc.registry.get(&server))
        .and_then(|r| r.catalog_preset_id);
    // Before the approval tiers: auto review sends the arguments to a model.
    let workspace = match WorkspaceCall::of(
        broker,
        &grant,
        catalog_preset_id.as_deref(),
        &method,
        parsed_json.as_ref(),
    ) {
        Ok(call) => call,
        Err(resp) => return resp,
    };
    if let Some(call) = &workspace
        && let Err(denied) = call.check()
    {
        return denied;
    }
    // A thread that asks a Google Workspace or Microsoft 365 connector for content is marked before anything is sent
    // or resolved for it, so no later answer that repeats the content enters long-term memory.
    if goat2_host_ports::connectors::provenance::private_output::is_private_content_source(
        &server,
        Some(&grant.upstream_url),
        catalog_preset_id.as_deref(),
    ) && goat2_host_ports::connectors::provenance::private_output::can_return_content(
        parsed_json.as_ref(),
        headers.contains_key("last-event-id"),
    ) && let Some(svc) = broker.connectors_service()
    {
        svc.mark_private_output([grant.thread_id.as_str()]);
    }
    // Lane W2-B12: receipts reserved by the policy checks below, consumed all-or-nothing only
    // right before the request is sent upstream.
    let mut dispatch_receipts: Vec<super::gateway_tiers::DispatchReceipt> = Vec::new();

    let mut held_changes = Vec::new();
    let mut standing = Vec::new();
    let rules = broker
        .connectors_service()
        .zip(parsed_json.as_ref())
        .map(|(svc, payload)| ApprovalRules::now(&svc, &server, payload));
    // Sends an email draft the server keeps. A person approved its content, which can change at the server.
    let mut sends_stored_draft = false;

    // The checks below read methods and tools, which an answer has none of.
    if let Some(ref payload) = parsed_json
        && !answers
    {
        let items: Vec<&Value> = match payload {
            Value::Array(arr) if !arr.is_empty() => arr.iter().collect(),
            Value::Object(_) => vec![payload],
            _ => {
                return refusal(
                    StatusCode::BAD_REQUEST,
                    "invalid_json_rpc",
                    "JSON-RPC batch array must not be empty.".to_owned(),
                );
            }
        };
        // The bot's tool list holds for every call of the request, whether or not the server is a registered
        // connector, and before anything is sent.
        let scope = goat2_contracts::SessionScope::on_server(
            bot_bindings.as_ref(),
            &server,
            active_account.as_deref(),
            broker
                .connectors_service()
                .is_some_and(|svc| svc.registry.get(&server).is_some()),
        );
        if !scope.is_all() {
            for item in &items {
                if has_misspelled_call_key(item) {
                    return refusal(
                        StatusCode::BAD_REQUEST,
                        "invalid_json_rpc",
                        "The keys 'method', 'params' and 'name' must be in lower case.".to_owned(),
                    );
                }
                if item.get("method").and_then(Value::as_str) != Some("tools/call") {
                    continue;
                }
                let name = item.pointer("/params/name").and_then(Value::as_str);
                if !name.is_some_and(|name| scope.allows(name)) {
                    return refusal(
                        StatusCode::FORBIDDEN,
                        "connector_tool_denied",
                        format!(
                            "This bot may not call the tool '{}' of '{shown}'.",
                            refusal_text::plain(name.unwrap_or_default(), 80)
                        ),
                    );
                }
            }
            // The server gets the request as it was checked: a key given twice is in it once.
            body = Bytes::from(payload.to_string());
        }
        let has_tools_call = items
            .iter()
            .any(|item| item.get("method").and_then(Value::as_str) == Some("tools/call"));
        for item in &items {
            if item.get("method").and_then(Value::as_str) == Some("tools/call")
                && let Some(tool_name) = item
                    .get("params")
                    .and_then(|p| p.get("name"))
                    .and_then(Value::as_str)
                && matches!(
                    goat2_host_ports::connectors::policy::ExternalSendLabeler::classify_with_context(
                        &server,
                        Some(&grant.upstream_url),
                        catalog_preset_id.as_deref(),
                        tool_name
                    ),
                    goat2_host_ports::connectors::policy::ExternalSendClassification::PermanentEmailDeletion
                )
            {
                return refusal(
                    StatusCode::FORBIDDEN,
                    "permanent_email_deletion_forbidden",
                    format!(
                        "Permanent email deletion ('{tool_name}') is forbidden; use trash or archive instead."
                    ),
                );
            }
        }
        if let Some(svc) = broker.connectors_service()
            && let Some(rec) = svc.registry.get(&server)
        {
            // P1-7: Lazily populate verified tool metadata per account from live `tools/list` if
            // cache is empty for this account; fail closed if verification fails on a tools/call.
            let mut tool_meta =
                svc.cached_tool_meta_for_account(&server, active_account.as_deref());
            if tool_meta.is_empty() && has_tools_call {
                if let Err(err) = broker
                    .verify_and_sync_connector_surface(
                        &server,
                        active_account.as_deref(),
                        allow_legacy_fallback,
                        grant.configured.as_deref(),
                    )
                    .await
                {
                    return refusal(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "surface_verification_failed",
                        format!("Could not verify tool surface for '{shown}': {err}"),
                    );
                }
                tool_meta = svc.cached_tool_meta_for_account(&server, active_account.as_deref());
            }
            let current_rec = svc.registry.get(&server).unwrap_or(rec);
            if let goat2_host_ports::connectors::scope::ScopeDecision::Deny { code, message } =
                goat2_host_ports::connectors::scope::BotScopeEvaluator::evaluate_jsonrpc_body(
                    &current_rec,
                    active_account.as_deref(),
                    bot_bindings.as_ref(),
                    &tool_meta,
                    payload,
                )
            {
                return refusal(StatusCode::FORBIDDEN, code, message);
            }
        }
        // Before a person is asked about a call the server would refuse.
        if let Some(refused) = broker.refused_calls(list_of, payload) {
            return refused.response();
        }
        // D5 External-send & high-risk one-shot enforcement (StandingGrant or single-use receipt)
        // for ALL non-Gmail external sends and high-risk writes!
        let caller_receipt_id = headers
            .get("x-goat-approval-receipt")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        // Lane W2-B12: per-tool approval tiers on top of the non-consuming D5 peek.
        let mut tier_satisfied = std::collections::HashSet::new();
        if let Some(svc) = broker.connectors_service() {
            let bot_id = broker.bot_id_for(&grant.thread_id);
            match super::gateway_tiers::check(
                &svc,
                &server,
                &grant.upstream_url,
                catalog_preset_id.as_deref(),
                &items,
                active_account.as_deref().unwrap_or("default"),
                bot_id.as_deref(),
                &grant.thread_id,
                broker.approval_origin_for(&grant.thread_id),
                policy_version,
                caller_receipt_id,
                headers
                    .get("x-goat-approval-request")
                    .and_then(|v| v.to_str().ok())
                    .map(str::trim)
                    .filter(|s| !s.is_empty()),
                goat2_host_ports::connectors::ConnectorService::now_ms(),
            )
            .await
            {
                Ok(check) => {
                    tier_satisfied = check.satisfied;
                    dispatch_receipts = check.dispatch_receipts;
                }
                Err(resp) => return resp,
            }
        }
        for (idx, item) in items.iter().enumerate() {
            if item.get("method").and_then(Value::as_str) != Some("tools/call") {
                continue;
            }
            // A person approved exactly this call on its card; its receipt is spent at dispatch.
            if tier_satisfied.contains(&idx) {
                continue;
            }
            let Some(tool_name) = item
                .get("params")
                .and_then(|p| p.get("name"))
                .and_then(Value::as_str)
            else {
                continue;
            };
            let args = item
                .get("params")
                .and_then(|p| p.get("arguments"))
                .unwrap_or(&Value::Null);
            let credit_spend_marked = broker
                .connectors_service()
                .is_some_and(|svc| {
                    svc.is_tool_marked_billable_for_account(
                        &server,
                        active_account.as_deref(),
                        tool_name,
                    )
                })
                || goat2_host_ports::connectors::policy::ExternalSendLabeler::is_marked_credit_or_billable_spend(
                    None,
                    Some(args),
                );
            let class =
                goat2_host_ports::connectors::policy::ExternalSendLabeler::classify_with_spend_context(
                    &server,
                    Some(&grant.upstream_url),
                    catalog_preset_id.as_deref(),
                    tool_name,
                    credit_spend_marked,
                );
            if matches!(
                class,
                goat2_host_ports::connectors::policy::ExternalSendClassification::CreditSpendConfirmation
                    | goat2_host_ports::connectors::policy::ExternalSendClassification::HighRiskOneShot
                    | goat2_host_ports::connectors::policy::ExternalSendClassification::ExternalMessageOrInvite
            ) {
                let Some(svc) = broker.connectors_service() else {
                    return refusal(
                        StatusCode::FORBIDDEN,
                        "connectors_unavailable",
                        "Connector policy service unavailable; refusing unverified external send fail-closed."
                            .to_owned(),
                    );
                };
                let now = goat2_host_ports::connectors::ConnectorService::now_ms();
                let acct_str = active_account.as_deref().unwrap_or("default");
                let target = super::gateway_tiers::item_target(args);
                let payload_hash = super::gateway_tiers::item_payload_hash(item);
                // Lane W2-B12: a non-consuming peek here; the caller's receipt is only reserved
                // and is consumed with every other receipt right before the upstream send.
                use goat2_host_ports::connectors::policy::D5Peek;
                let peek = svc.standing_grants.peek_d5_policy_with_spend(
                    &server,
                    Some(&grant.upstream_url),
                    catalog_preset_id.as_deref(),
                    acct_str,
                    tool_name,
                    target,
                    &payload_hash,
                    caller_receipt_id,
                    policy_version,
                    now,
                    credit_spend_marked,
                );
                let reserve_header_receipt = match peek {
                    D5Peek::HardBlock { code, message } => {
                        return refusal(StatusCode::FORBIDDEN, code, message);
                    }
                    D5Peek::ConsentRequired {
                        standing_grant_matches: true,
                        ..
                    } => {
                        standing.push(StandingUse {
                            tool_name: tool_name.to_owned(),
                            target: target.map(str::to_owned),
                            payload_hash: payload_hash.clone(),
                            spends: credit_spend_marked,
                        });
                        false
                    }
                    D5Peek::ConsentRequired {
                        has_valid_receipt: true,
                        ..
                    }
                    | D5Peek::HumanReceiptRequired {
                        has_valid_receipt: true,
                        ..
                    } => true,
                    D5Peek::ConsentRequired { .. } => {
                        return refusal(
                            StatusCode::FORBIDDEN,
                            "external_send_consent_required",
                            format!(
                                "External send '{tool_name}' on '{shown}' requires per-call approval or a 4-tuple standing grant."
                            ),
                        );
                    }
                    D5Peek::HumanReceiptRequired {
                        class:
                            goat2_host_ports::connectors::policy::ExternalSendClassification::CreditSpendConfirmation,
                        ..
                    } => {
                        return refusal(
                            StatusCode::FORBIDDEN,
                            "credit_spend_confirmation_required",
                            format!(
                                "Credit or billable spend action '{tool_name}' on '{shown}' requires an explicit one-shot CreditSpendConfirmation even at Full Access."
                            ),
                        );
                    }
                    D5Peek::HumanReceiptRequired { .. } => {
                        return refusal(
                            StatusCode::FORBIDDEN,
                            "high_risk_one_time_receipt_required",
                            format!(
                                "High-risk action '{tool_name}' requires a one-time value-bound human approval receipt."
                            ),
                        );
                    }
                    D5Peek::DraftToSend | D5Peek::Unconstrained => false,
                };
                if reserve_header_receipt && let Some(rid) = caller_receipt_id {
                    dispatch_receipts.push(super::gateway_tiers::DispatchReceipt {
                        receipt_id: rid.to_owned(),
                        account_id: acct_str.to_owned(),
                        connector_id: server.clone(),
                        action: tool_name.to_owned(),
                        effective_payload_hash: payload_hash,
                        policy_version,
                        request_id: None,
                    });
                }
            }
        }
        // From here to the answer no other change runs through this declarative connector: the draft that is checked
        // below is the one that is sent.
        held_changes.extend(broker.hold_connector_changes(&server, payload).await);
        // D5 Gmail Draft->Send enforcement even at Full Access:
        // 1. P1-1: Refuse mixed JSON-RPC batches combining Draft->Send with other tool calls.
        // 2. P1-2: Resolve live draft contents host-side whenever `draftId` is referenced (fail-closed).
        // 3. P1-4: Canonicalize `send_draft` dispatch body to strictly `{ draftId }` (stripping spoofed overrides).
        // 4. P1-1: Verify ALL batch items atomically BEFORE consuming any single-use receipt.
        // 5. P1-1: Register per-item pending approval + single-item `PendingDraftSendDispatch`.
        let is_batch_array = payload.is_array();
        let mut draft_send_entries: Vec<(
            goat2_host_ports::connectors::policy::EffectiveEmailPayload,
            String,
            Vec<u8>,
        )> = Vec::new();
        for item in &items {
            if item.get("method").and_then(Value::as_str) == Some("tools/call")
                && let Some(tool_name) = item
                    .get("params")
                    .and_then(|p| p.get("name"))
                    .and_then(Value::as_str)
                && matches!(
                    goat2_host_ports::connectors::policy::ExternalSendLabeler::classify_with_context(
                        &server,
                        Some(&grant.upstream_url),
                        catalog_preset_id.as_deref(),
                        tool_name
                    ),
                    goat2_host_ports::connectors::policy::ExternalSendClassification::GmailDraftToSend
                )
            {
                let acct = active_account
                    .clone()
                    .unwrap_or_else(|| "default".to_owned());
                let args = item
                    .get("params")
                    .and_then(|p| p.get("arguments"))
                    .unwrap_or(&Value::Null);
                let draft_id = args
                    .get("draftId")
                    .or_else(|| args.get("draft_id"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                sends_stored_draft |= draft_id.is_some();
                let resolved_draft = if let Some(did) = draft_id {
                    resolve_upstream_draft_for_url(
                        broker,
                        &grant.upstream_url,
                        &server,
                        active_account.as_deref(),
                        allow_legacy_fallback,
                        grant.configured.as_deref(),
                        DraftRef {
                            draft_id: did,
                            mailbox: args.get("mailbox").and_then(Value::as_str),
                        },
                    )
                    .await
                } else {
                    None
                };
                match goat2_host_ports::connectors::ConnectorService::build_effective_email_payload_verified(
                    &server,
                    &acct,
                    tool_name,
                    args,
                    resolved_draft.as_ref(),
                    policy_version,
                ) {
                    Ok(email_payload) => {
                        let single_item_bytes = if let Some(did) = draft_id {
                            // Strip any spoofed caller override fields on `send_draft`: forward
                            // ONLY the verified `draftId` (and Outlook's shared mailbox) with the original
                            // JSON-RPC `id`.
                            let canonical_req = json!({
                                "jsonrpc": "2.0",
                                "id": item.get("id").cloned().unwrap_or(Value::Null),
                                "method": "tools/call",
                                "params": {
                                    "name": tool_name,
                                    "arguments": goat2_host_ports::connectors::policy::draft_send_arguments(
                                        &server,
                                        Some(&grant.upstream_url),
                                        catalog_preset_id.as_deref(),
                                        did,
                                        args,
                                    )
                                }
                            });
                            serde_json::to_vec(&canonical_req).unwrap_or_default()
                        } else if is_batch_array {
                            serde_json::to_vec(item).unwrap_or_default()
                        } else {
                            body.to_vec()
                        };
                        draft_send_entries.push((
                            email_payload,
                            tool_name.to_owned(),
                            single_item_bytes,
                        ));
                    }
                    Err(err) => {
                        return refusal(
                            StatusCode::FORBIDDEN,
                            "draft_or_attachment_unverifiable",
                            err.to_string(),
                        );
                    }
                }
            }
        }
        if !draft_send_entries.is_empty() {
            // P1-1: Never allow a mixed batch combining Draft->Send with unrelated tool calls.
            if is_batch_array && draft_send_entries.len() != items.len() {
                return refusal(
                    StatusCode::FORBIDDEN,
                    "draft_to_send_mixed_batch_forbidden",
                    "Email sends requiring Draft-to-Send approval cannot be mixed with other calls in a JSON-RPC batch.".to_owned(),
                );
            }
            let Some(svc) = broker.connectors_service() else {
                return refusal(
                    StatusCode::FORBIDDEN,
                    "draft_to_send_approval_required",
                    "Human Draft-to-Send approval is required even at Full Access.".to_owned(),
                );
            };
            let now = goat2_host_ports::connectors::ConnectorService::now_ms();
            let hashes: Vec<String> = draft_send_entries
                .iter()
                .map(|(p, _, _)| p.effective_payload_hash())
                .collect();
            let batch_keys: Vec<(&str, &str, &str, u64)> = draft_send_entries
                .iter()
                .zip(hashes.iter())
                .map(|((p, _, _), h)| {
                    (
                        p.account_id.as_str(),
                        p.connector_id.as_str(),
                        h.as_str(),
                        p.policy_version,
                    )
                })
                .collect();
            if let Err(missing_idx) =
                svc.consume_approved_draft_sends_batch_atomic(&batch_keys, now)
            {
                let origin = Some(broker.approval_origin_for(&grant.thread_id));
                let mut primary_approval =
                    (String::new(), String::new(), hashes[missing_idx].clone());
                let mut pending_cards = Vec::new();
                for (idx, ((email_payload, tool_name, single_bytes), hash)) in
                    draft_send_entries.iter().zip(hashes.iter()).enumerate()
                {
                    // P1-8: Store immutable dispatch BEFORE publishing approval preview so a
                    // concurrent Approve click can NEVER observe the card before dispatch exists.
                    let preview = svc.register_draft_to_send_with_dispatch(
                        email_payload,
                        origin.clone(),
                        now,
                        |_aid, eff_hash, expires_at_ms| {
                            goat2_host_ports::connectors::PendingDraftSendDispatch {
                                server: server.clone(),
                                thread_id: grant.thread_id.clone(),
                                account_id: active_account.clone(),
                                explicit_account: explicit_account_header,
                                tool_name: tool_name.clone(),
                                draft_id: email_payload.draft_id.clone(),
                                body_bytes: single_bytes.clone(),
                                effective_payload_hash: eff_hash.to_owned(),
                                policy_version: email_payload.policy_version,
                                expires_at_ms,
                            }
                        },
                    );
                    let (approval_id, approval_hash) = match &preview {
                        goat2_contracts::ConnectorApprovalPreview::DraftToSend {
                            approval_id,
                            approval_hash,
                            ..
                        } => (approval_id.clone(), approval_hash.clone()),
                        _ => (String::new(), String::new()),
                    };
                    if !approval_id.is_empty() {
                        pending_cards.push(json!({
                            "approvalId": approval_id,
                            "approvalHash": approval_hash,
                            "effectivePayloadHash": hash,
                        }));
                    }
                    if idx == missing_idx {
                        primary_approval = (approval_id, approval_hash, hash.clone());
                    }
                }
                return (
                    StatusCode::FORBIDDEN,
                    [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
                    axum::Json(serde_json::json!({
                        "code": "draft_to_send_approval_required",
                        "message": "Human Draft-to-Send approval is required even at Full Access.",
                        "approvalId": primary_approval.0,
                        "approvalHash": primary_approval.1,
                        "effectivePayloadHash": primary_approval.2,
                        "approvals": pending_cards,
                    })),
                )
                    .into_response();
            }
        }
    }
    // No token or secret is read for a declarative connector whose definition is not the installed one.
    let declarative = match broker.declarative_connector(&server) {
        Ok(connector) => connector,
        Err(e) => return refusal(StatusCode::FORBIDDEN, e.code(), e.to_string()),
    };
    let is_non_oauth_managed = broker.connectors_service().is_some_and(|svc| {
        svc.registry.get(&server).is_some_and(|rec| {
            matches!(
                rec.spec,
                goat2_contracts::ConnectorTierSpec::Mcp {
                    oauth_supported: false,
                    ..
                }
            )
        })
    });
    let UpstreamCredential {
        authorization,
        token,
        policy,
    } = match broker
        .upstream_credential(
            &server,
            &grant.upstream_url,
            active_account.as_deref(),
            allow_legacy_fallback,
            grant.configured.as_deref(),
            is_non_oauth_managed,
        )
        .await
    {
        Ok(credential) => credential,
        Err(TokenFailure::Refused(_)) => {
            return sign_in_required(&server, active_account.as_deref(), &body);
        }
        Err(TokenFailure::Transient) => return refresh_unavailable(&server),
        Err(TokenFailure::AuthModeConflict) => {
            return refusal(
                StatusCode::FORBIDDEN,
                "mcp_gateway_auth_mode_changed",
                format!(
                    "The sign-in settings of the MCP server '{shown}' changed since this session started; start a new turn."
                ),
            );
        }
    };
    // P1-1: Any external MCP tool call taints active runs on this thread with ExternalToolOutput
    // so untrusted MCP responses cannot trigger same-turn `connector.install` / `connector.uninstall`.
    if parsed_json.as_ref().is_some_and(|p| match p {
        Value::Object(o) => o.get("method").and_then(Value::as_str) == Some("tools/call"),
        Value::Array(arr) => arr
            .iter()
            .any(|i| i.get("method").and_then(Value::as_str) == Some("tools/call")),
        _ => false,
    }) && let Some(svc) = broker.connectors_service()
    {
        svc.provenance.record_thread_source(
            &grant.thread_id,
            goat2_host_ports::connectors::provenance::TurnProvenanceSource::ExternalToolOutput,
        );
    }
    let mut call = HostCall {
        broker: broker.clone(),
        grant: grant.clone(),
        account_id: active_account.clone(),
        needs_no_sign_in: is_non_oauth_managed,
        registered: broker
            .connectors_service()
            .is_some_and(|svc| svc.registry.get(&server).is_some()),
        headers: HostCall::session_headers(&headers),
    };
    let lost = broker.lost_call(list_of, parsed_json.as_ref());
    let up = Upstream {
        broker,
        grant: &grant,
        policy,
        method: &method,
        incoming: &headers,
        body: &body,
        declarative: declarative.as_ref(),
        lost: lost.as_ref(),
    };
    let repeatable = method == Method::POST
        && declarative.is_none()
        && !sends_stored_draft
        && parsed_json
            .as_ref()
            .is_some_and(session_recovery::may_repeat);
    let gate = ReplayGate {
        broker,
        grant: &grant,
        account_id: active_account.as_deref(),
        preset: catalog_preset_id.as_deref(),
        workspace: workspace.as_ref(),
        payload: parsed_json.as_ref().filter(|_| !answers),
        policy_version,
        rules,
        standing,
    };
    let mut chance = SecondChance {
        engine: engine_session.filter(|_| repeatable),
        headers: &headers,
        gate: &gate,
    };
    let returns_data = parsed_json.as_ref().is_some_and(|payload| {
        let item_returns_data = |item: &Value| {
            matches!(
                item.get("method").and_then(Value::as_str),
                Some(
                    "tools/call"
                        | "resources/read"
                        | "resources/list"
                        | "resources/templates/list"
                        | "prompts/get"
                        | "prompts/list"
                        | "completion/complete"
                )
            )
        };
        payload.as_array().map_or_else(
            || item_returns_data(payload),
            |a| a.iter().any(item_returns_data),
        )
    });
    // The request is fully prepared (address checked, client built) before any receipt is spent.
    let prepared = match up.prepare(authorization.as_deref()).await {
        Ok(req) => req,
        Err(resp) => return resp,
    };
    // Refused before the thread is marked: a call that is not sent brings nothing.
    if returns_data && broker.disconnect_unfinished(&server) {
        return access_not_recorded(&server, "this connector is being disconnected");
    }
    // The call passed every other check: mark the thread before any data can come back.
    if let Some(call) = &workspace
        && let Err(denied) = call.admit()
    {
        return denied;
    }
    if returns_data && let Err(error) = broker.record_google_access(&server, &grant.thread_id) {
        return access_not_recorded(&server, &error);
    }
    // Lane W2-B12: the one place approval receipts are consumed, all-or-nothing, right before
    // the prepared request leaves for the upstream server.
    if !dispatch_receipts.is_empty() {
        let Some(svc) = broker.connectors_service() else {
            return refusal(
                StatusCode::FORBIDDEN,
                "connectors_unavailable",
                "Connector policy service unavailable; refusing unverified external send fail-closed."
                    .to_owned(),
            );
        };
        if let Err(resp) = super::gateway_tiers::consume_at_dispatch(
            &svc,
            &dispatch_receipts,
            goat2_host_ports::connectors::ConnectorService::now_ms(),
        ) {
            return resp;
        }
    }
    let first = match up.dispatch(prepared).await {
        Ok(resp) => resp,
        Err(resp) => return resp,
    };
    let first = match chance
        .take(&up, &mut call, authorization.as_deref(), first)
        .await
    {
        Ok(resp) => resp,
        Err(resp) => return resp,
    };
    // No sign-in replaces a configured header, so its refusal asks for none.
    let resp = if grant.configured.is_some() {
        if first.status() == reqwest::StatusCode::UNAUTHORIZED {
            return refusal(
                StatusCode::BAD_GATEWAY,
                "mcp_gateway_header_refused",
                format!(
                    "The MCP server '{shown}' refused its configured Authorization header. Check it in GOAT Settings > Skills & MCP."
                ),
            );
        }
        first
    } else if first.status() == reqwest::StatusCode::UNAUTHORIZED {
        let first_challenge =
            super::challenge::parse_bearer_challenge_headers(first.headers(), policy);
        if first_challenge
            .as_ref()
            .is_some_and(|c| c.is_insufficient_scope())
        {
            let ch = first_challenge.as_ref();
            if let Some(c) = ch {
                broker.record_challenge(
                    &server,
                    active_account.as_deref(),
                    &grant.upstream_url,
                    c.clone(),
                );
                broker.note_change();
            }
            let scopes = ch.map(|c| c.scopes.as_slice()).unwrap_or(&[]);
            return sign_in_required_with_challenge(
                &server,
                active_account.as_deref(),
                &body,
                "mcp_oauth_insufficient_scope",
                insufficient_scope_message(&server, scopes),
                ch,
            );
        }
        let Some(ref token) = token else {
            if let Some(ref c) = first_challenge {
                broker.record_challenge(
                    &server,
                    active_account.as_deref(),
                    &grant.upstream_url,
                    c.clone(),
                );
                broker.note_change();
            }
            return sign_in_required_with_challenge(
                &server,
                active_account.as_deref(),
                &body,
                "mcp_oauth_sign_in_required",
                sign_in_message(&server),
                first_challenge.as_ref(),
            );
        };
        drop(first);
        let refreshed = broker
            .refresh_token(
                &server,
                active_account.as_deref(),
                allow_legacy_fallback,
                Some(&grant.upstream_url),
                token,
            )
            .await;
        if refreshed == Err(TokenFailure::Transient) {
            return refresh_unavailable(&server);
        }
        let Ok(fresh) = refreshed else {
            if let Some(ref c) = first_challenge {
                broker.record_challenge(
                    &server,
                    active_account.as_deref(),
                    &grant.upstream_url,
                    c.clone(),
                );
            }
            return sign_in_required_with_challenge(
                &server,
                active_account.as_deref(),
                &body,
                "mcp_oauth_sign_in_required",
                sign_in_message(&server),
                first_challenge.as_ref(),
            );
        };
        // Gate D-1 P1-3 invariant: ONLY auto-retry once on 401 when EVERY item in the body is
        // independently host-verified replay-safe. Never resend non-replayable writes or mixed batches!
        let tool_meta = broker
            .connectors_service()
            .map(|svc| svc.cached_tool_meta_for_account(&server, active_account.as_deref()))
            .unwrap_or_default();
        // An answer the server refused with 401 reached nothing, and the engine cannot send it again.
        let replay_safe = answers || parsed_json.as_ref().is_some_and(|payload| {
            goat2_host_ports::connectors::scope::BotScopeEvaluator::is_host_verified_replay_safe_on_401(
                &server,
                &tool_meta,
                payload,
            )
        });
        if !replay_safe {
            return sign_in_required_with_reason(
                &server,
                &body,
                "write_auth_retry_required",
                format!(
                    "Token refreshed for '{shown}', but this non-replayable write/batch request was not automatically resubmitted. Verify state and retry explicitly."
                ),
            );
        }
        let fresh_authorization = format!("Bearer {fresh}");
        // discipline-allow: suppression-reason the error is the HTTP answer, as elsewhere in the gateway
        #[allow(clippy::result_large_err)]
        let allowed = || gate.check();
        let again = match up.send_again(Some(&fresh_authorization), allowed).await {
            Ok(resp) => {
                chance
                    .take(&up, &mut call, Some(&fresh_authorization), resp)
                    .await
            }
            refused => refused,
        };
        match again {
            Ok(resp) if resp.status() == reqwest::StatusCode::UNAUTHORIZED => {
                let retry_challenge =
                    super::challenge::parse_bearer_challenge_headers(resp.headers(), policy)
                        .or(first_challenge);
                let is_step_up = retry_challenge
                    .as_ref()
                    .is_some_and(|c| c.is_insufficient_scope());
                if let Some(ref c) = retry_challenge {
                    broker.record_challenge(
                        &server,
                        active_account.as_deref(),
                        &grant.upstream_url,
                        c.clone(),
                    );
                }
                if is_step_up {
                    broker.note_change();
                    let scopes = retry_challenge
                        .as_ref()
                        .map(|c| c.scopes.as_slice())
                        .unwrap_or(&[]);
                    return sign_in_required_with_challenge(
                        &server,
                        active_account.as_deref(),
                        &body,
                        "mcp_oauth_insufficient_scope",
                        insufficient_scope_message(&server, scopes),
                        retry_challenge.as_ref(),
                    );
                }
                broker
                    .mark_rejected_for_account(
                        &server,
                        active_account.as_deref(),
                        allow_legacy_fallback,
                        &fresh,
                    )
                    .await;
                return sign_in_required_with_challenge(
                    &server,
                    active_account.as_deref(),
                    &body,
                    "mcp_oauth_sign_in_required",
                    sign_in_message(&server),
                    retry_challenge.as_ref(),
                );
            }
            Ok(resp) if resp.status() == reqwest::StatusCode::FORBIDDEN => {
                if let Some(challenge) =
                    super::challenge::parse_bearer_challenge_headers(resp.headers(), policy)
                        .filter(|c| c.is_insufficient_scope())
                {
                    broker.record_challenge(
                        &server,
                        active_account.as_deref(),
                        &grant.upstream_url,
                        challenge.clone(),
                    );
                    broker.note_change();
                    return sign_in_required_with_challenge(
                        &server,
                        active_account.as_deref(),
                        &body,
                        "mcp_oauth_insufficient_scope",
                        insufficient_scope_message(&server, &challenge.scopes),
                        Some(&challenge),
                    );
                }
                resp
            }
            Ok(resp) => resp,
            Err(resp) => return resp,
        }
    } else if first.status() == reqwest::StatusCode::FORBIDDEN {
        if let Some(challenge) =
            super::challenge::parse_bearer_challenge_headers(first.headers(), policy)
                .filter(|c| c.is_insufficient_scope())
        {
            broker.record_challenge(
                &server,
                active_account.as_deref(),
                &grant.upstream_url,
                challenge.clone(),
            );
            broker.note_change();
            return sign_in_required_with_challenge(
                &server,
                active_account.as_deref(),
                &body,
                "mcp_oauth_insufficient_scope",
                insufficient_scope_message(&server, &challenge.scopes),
                Some(&challenge),
            );
        }
        first
    } else {
        first
    };
    // Lane W2-B12: a tools/list answer never shows tools the person set to Blocked.
    let blocked = broker
        .connectors_service()
        .map(|svc| svc.tool_tiers.blocked_tool_names(&server))
        .unwrap_or_default();
    let lists_tools = parsed_json.as_ref().is_some_and(|p| match p {
        Value::Object(o) => o.get("method").and_then(Value::as_str) == Some("tools/list"),
        Value::Array(arr) => arr
            .iter()
            .any(|i| i.get("method").and_then(Value::as_str) == Some("tools/list")),
        _ => false,
    });
    let blocked = if lists_tools { blocked } else { Vec::new() };
    if resp.status().is_success()
        && let Some(message) = parsed_json
            .as_ref()
            .filter(|m| m.get("method").and_then(Value::as_str) == Some("initialize"))
    {
        session
            .upstream
            .remember(resp.headers(), message.get("params"));
    }
    call.adopt_session(resp.headers());
    // An error of the server (a session it ended, above all) goes back as it is.
    if let Some((id, describe)) = described
        && resp.status().is_success()
    {
        return describe_answer(resp, &call, id, describe, &blocked).await;
    }
    // Only a request of its own is shortened, since the pages of a list are read one by one.
    let short_list = parsed_json
        .as_ref()
        .filter(|m| m.is_object() && lists_tools && grant.short_lists)
        .filter(|_| !session.describe_name_taken())
        .map(|m| m.pointer("/params/cursor").is_none_or(Value::is_null));
    let asked = requests_in(parsed_json.as_ref());
    let first_page = parsed_json
        .as_ref()
        .is_some_and(|m| m.is_object() && m.pointer("/params/cursor").is_none_or(Value::is_null));
    let filter = MessageFilter::new(
        call,
        asked,
        blocked,
        lists_tools.then_some(first_page),
        short_list,
        lost.clone(),
    );
    let event_stream = is_event_stream(&resp);
    match workspace {
        // A quota answer is read whole, whatever the server calls it.
        Some(call) if event_stream && resp.status() != StatusCode::TOO_MANY_REQUESTS => {
            call.stream_back(resp, filter)
        }
        None if event_stream => stream_back(resp, filter),
        workspace => whole_back(resp, filter, workspace, lost.as_ref()).await,
    }
}

fn content_type_is(resp: &reqwest::Response, kind: &str) -> bool {
    resp.headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case(kind))
}

fn is_event_stream(resp: &reqwest::Response) -> bool {
    content_type_is(resp, "text/event-stream")
}

/// The status and headers of an upstream answer that go back, without its content type: the gateway names the kind it read,
/// since clients accept other spellings than it does. A redirect is never followed or passed on: its Location could
/// point the engine elsewhere.
pub(super) fn answer_head(resp: &reqwest::Response) -> (StatusCode, HeaderMap) {
    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let status = if status.is_redirection() {
        StatusCode::BAD_GATEWAY
    } else {
        status
    };
    let mut headers = HeaderMap::new();
    for name in FORWARD_RESPONSE_HEADERS {
        if let Some(value) = resp.headers().get(name) {
            headers.insert(HeaderName::from_static(name), value.clone());
        }
    }
    (status, headers)
}

pub(super) fn with_head((status, headers): (StatusCode, HeaderMap), body: Body) -> Response {
    let mut out = Response::new(body);
    *out.status_mut() = status;
    *out.headers_mut() = headers;
    out
}

/// An answer that is no event stream, read whole (same cap) because its messages are checked before the engine gets one.
/// JSON goes back as JSON whatever the server called it. The text of an error goes back as text.
/// Google Workspace data is checked once more before any of it is read for the engine or the person.
async fn whole_back(
    resp: reqwest::Response,
    filter: MessageFilter,
    workspace: Option<WorkspaceCall>,
    lost: Option<&LostCall>,
) -> Response {
    let (status, mut headers) = answer_head(&resp);
    if matches!(status, StatusCode::ACCEPTED | StatusCode::NO_CONTENT) {
        // The status is the whole answer. Some servers add a word to it.
        return with_head((status, headers), Body::empty());
    }
    let awaited = filter.is_awaited();
    let read = read_bounded_bytes(resp, MAX_GATEWAY_RESPONSE_BYTES);
    let bytes = if awaited {
        read.await.ok()
    } else {
        // Nothing the engine asked for takes this long.
        let read = tokio::time::timeout(UNAWAITED_ANSWER_TIME, read).await;
        read.ok().and_then(Result::ok)
    };
    let Some(bytes) = bytes else {
        if let Some(lost) = lost {
            return lost.response();
        }
        return refusal(
            StatusCode::BAD_GATEWAY,
            "mcp_gateway_upstream_unreachable",
            "The MCP server's answer could not be read.".to_owned(),
        );
    };
    let raw = String::from_utf8_lossy(&bytes).into_owned();
    if let Some(call) = &workspace {
        if let Err(denied) = call.check() {
            return denied;
        }
        if status == StatusCode::TOO_MANY_REQUESTS {
            return call.quota_answer(&raw);
        }
    }
    let (kind, text) = match filter.body(raw.clone()) {
        Some(text) => (
            "application/json",
            match &workspace {
                Some(call) => call.plain_quota(text),
                None => text,
            },
        ),
        None if !status.is_success() => ("text/plain; charset=utf-8", raw),
        // The engine sent no request, so it needs the status only.
        None if !awaited => ("text/plain; charset=utf-8", String::new()),
        // The call may have run all the same.
        None if let Some(lost) = lost => return lost.response(),
        None => {
            return refusal(
                StatusCode::BAD_GATEWAY,
                "mcp_gateway_unreadable_answer",
                "The MCP server's answer is neither JSON nor an event stream.".to_owned(),
            );
        }
    };
    let text = match lost
        .filter(|_| status.is_success())
        .map(|lost| lost.complete(&text))
    {
        Some(Ok(Some(body))) => body.to_string(),
        _ => text,
    };
    if !text.is_empty() {
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    }
    let mut redactor = goat2_secret_redaction::StreamingRedactor::new(64);
    let mut body = redactor.push(&text);
    body.push_str(&redactor.finish());
    with_head((status, headers), Body::from(body))
}

/// The JSON-RPC answer with this id in an upstream response, as JSON or as an event stream.
pub(super) async fn read_answer(mut resp: reqwest::Response, id: &Value) -> Option<Value> {
    let with_id = |text: &str| {
        serde_json::from_str::<Value>(text)
            .ok()
            .filter(|m| m.get("id") == Some(id) && m.get("method").is_none())
    };
    if !is_event_stream(&resp) {
        let bytes = read_bounded_bytes(resp, MAX_GATEWAY_RESPONSE_BYTES).await;
        return with_id(&String::from_utf8_lossy(&bytes.ok()?));
    }
    let (mut events, mut carry, mut total) = (EventReader::default(), Vec::new(), 0);
    while let Ok(Some(chunk)) = resp.chunk().await {
        total += chunk.len();
        if total > MAX_GATEWAY_RESPONSE_BYTES {
            return None;
        }
        carry.extend_from_slice(&chunk);
        events.push(&drain_utf8_for_redaction(&mut carry));
        while let Some(event) = events.next_event() {
            if let Some(answer) = event_data(&event).and_then(|data| with_id(&data)) {
                return Some(answer);
            }
        }
    }
    event_data(&events.rest()).and_then(|data| with_id(&data))
}

/// Answers a goat_describe_tools call from the server's tool list. resp is the first page.
async fn describe_answer(
    mut resp: reqwest::Response,
    call: &HostCall,
    id: Value,
    mut describe: DescribeCall,
    blocked: &[String],
) -> Response {
    let unreadable = || {
        refusal(
            StatusCode::BAD_GATEWAY,
            "mcp_gateway_upstream_unreachable",
            "The MCP server's tool list could not be read.".to_owned(),
        )
    };
    let head = answer_head(&resp);
    let mut first_page = true;
    loop {
        let Some(answer) = read_answer(resp, &id).await else {
            return unreadable();
        };
        let text = goat2_host_ports::connectors::scope::strip_blocked_tools_from_body(
            &answer.to_string(),
            blocked,
        );
        let Ok(mut answer) = serde_json::from_str::<Value>(&text) else {
            return unreadable();
        };
        let Some(result) = answer.get_mut("result") else {
            // The server's own error, as the engine would have got it.
            return json_answer(head, &answer);
        };
        call.broker()
            .ingest_tools(call.list_of(), result, std::mem::take(&mut first_page));
        let Some(cursor) = describe.add_page(result) else {
            break;
        };
        let next = json!({"jsonrpc": "2.0", "id": id, "method": "tools/list", "params": {"cursor": cursor}});
        match call.post(&next).await {
            Some(page) if page.status().is_success() => resp = page,
            _ => return unreadable(),
        }
    }
    json_answer(
        head,
        &json!({"jsonrpc": "2.0", "id": id, "result": describe.finish()}),
    )
}

fn json_answer((status, mut headers): (StatusCode, HeaderMap), message: &Value) -> Response {
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    let text = goat2_secret_redaction::redact_text(&message.to_string());
    with_head((status, headers), Body::from(text))
}

/// The draft a send names, and the shared Outlook mailbox it is in.
struct DraftRef<'a> {
    draft_id: &'a str,
    mailbox: Option<&'a str>,
}

/// Host-side live resolution of a Gmail draft referenced by `draftId` so the human approval card
/// and effective payload hash bind the REAL draft recipients/Bcc/body/attachments rather than
/// caller-supplied metadata. Rejects `isError: true`, JSON-RPC errors, and non-draft results
/// fail-closed (`None`).
async fn resolve_upstream_draft_for_url(
    broker: &McpOAuthBroker,
    upstream_url: &str,
    server: &str,
    account_id: Option<&str>,
    allow_legacy_fallback: bool,
    configured: Option<&ConfiguredHeader>,
    draft: DraftRef<'_>,
) -> Option<Value> {
    let DraftRef { draft_id, mailbox } = draft;
    let UpstreamCredential {
        authorization,
        token,
        policy,
        ..
    } = broker
        .upstream_credential(
            server,
            upstream_url,
            account_id,
            allow_legacy_fallback,
            configured,
            false,
        )
        .await
        .ok()?;
    if let Some(draft) = broker
        .declarative_draft(server, token.as_deref(), draft_id, mailbox)
        .await
    {
        return draft;
    }
    let checked = broker.guard.check(upstream_url, policy).await.ok()?;
    let client = broker.guard.streaming_client_for(&checked).ok()?;
    // Official Gmail MCP `get_draft` arguments: strictly `draftId` + `messageFormat: "FULL_CONTENT"`
    // so full recipients (`toRecipients`/`ccRecipients`/`bccRecipients`), plaintext/HTML bodies, and
    // attachments are returned without non-standard extra keys.
    let body = json!({
        "jsonrpc": "2.0",
        "id": "goat-host-resolve-draft",
        "method": "tools/call",
        "params": {
            "name": "get_draft",
            "arguments": { "draftId": draft_id, "messageFormat": "FULL_CONTENT" }
        }
    });
    let resp = client
        .post(checked.url.clone())
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json")
        .header(header::AUTHORIZATION, authorization.unwrap_or_default())
        .json(&body)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = read_bounded_bytes(resp, MAX_MCP_AUX_RESPONSE_BYTES)
        .await
        .ok()?;
    let val: Value = serde_json::from_slice(&bytes).ok()?;
    if val.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
        || val.get("id").and_then(Value::as_str) != Some("goat-host-resolve-draft")
    {
        return None;
    }
    if val.get("error").is_some() {
        return None;
    }
    let result = val.get("result")?;
    if result.get("isError") == Some(&Value::Bool(true)) {
        return None;
    }
    let candidate = if let Some(sc) = result.get("structuredContent").filter(|v| v.is_object()) {
        sc.clone()
    } else if let Some(draft) = result.get("draft").filter(|v| v.is_object()) {
        draft.clone()
    } else if let Some(text) = result
        .get("content")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|c| c.get("text"))
        .and_then(Value::as_str)
        && let Ok(parsed) = serde_json::from_str::<Value>(text)
        && parsed.is_object()
    {
        parsed
    } else if result.is_object() {
        result.clone()
    } else {
        return None;
    };
    let looks_like_draft = [
        "toRecipients",
        "ccRecipients",
        "bccRecipients",
        "sender",
        "plaintextBody",
        "to",
        "cc",
        "bcc",
        "subject",
        "body",
        "bodyText",
        "textBody",
        "text",
        "htmlBody",
        "bodyHtml",
        "html",
    ]
    .iter()
    .any(|k| {
        candidate
            .get(*k)
            .or_else(|| candidate.get("message").and_then(|m| m.get(*k)))
            .is_some()
    });
    looks_like_draft.then_some(candidate)
}

/// One gateway call's upstream request, sent again after a refresh and in a new session ([SecondChance]).
pub(super) struct Upstream<'a> {
    broker: &'a McpOAuthBroker,
    grant: &'a GatewayGrant,
    policy: super::net_guard::EndpointPolicy,
    method: &'a Method,
    incoming: &'a HeaderMap,
    body: &'a Bytes,
    /// Set when the server is a declarative connector: the engine takes the place of the MCP server.
    declarative: Option<&'a goat2_host_ports::connectors::declarative::Connector>,
    /// The answer when the request arrived and nothing came back.
    lost: Option<&'a LostCall>,
}

impl<'a> Upstream<'a> {
    /// The same request with the headers of another session.
    pub(super) fn with_headers<'b>(&'b self, incoming: &'b HeaderMap) -> Upstream<'b> {
        Upstream { incoming, ..*self }
    }

    /// The server's address is checked against the policy fixed at sign-in on every call and
    /// the request is pinned to the checked address, so a name that later resolves to a
    /// private, loopback or metadata address never receives the bearer.
    ///
    /// For a request that was sent before. allowed looks once more at what the person allows, after the last wait
    /// before the sending: a refresh, a new session and the name lookup take time.
    pub(super) async fn send_again(
        &self,
        authorization: Option<&str>,
        allowed: impl FnOnce() -> Result<(), Response>,
    ) -> Result<reqwest::Response, Response> {
        let req = self.prepare(authorization).await?;
        allowed()?;
        self.dispatch(req).await
    }

    /// Sends a request [Self::prepare] built.
    async fn dispatch(&self, prepared: Prepared) -> Result<reqwest::Response, Response> {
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
        client.execute(req).await.map_err(|error| {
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
    async fn prepare(&self, authorization: Option<&str>) -> Result<Prepared, Response> {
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
        let server = server_label(&self.grant.server);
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

/// The last events of a stream that broke off, None when the engine gets it broken.
fn last_words(
    filter: Option<&mut MessageFilter>,
    redactor: Option<goat2_secret_redaction::StreamingRedactor>,
) -> Option<String> {
    let last = filter
        .map(MessageFilter::broken)
        .filter(|text| !text.is_empty())?;
    let Some(mut redactor) = redactor else {
        return Some(last);
    };
    let mut out = redactor.push(&last);
    out.push_str(&redactor.finish());
    Some(out)
}

/// Streams an event stream back, redacted, after filter read it event by event.
fn stream_back(resp: reqwest::Response, filter: MessageFilter) -> Response {
    let (status, mut headers) = answer_head(&resp);
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    let stream = futures_util::stream::unfold(
        (
            Some(resp),
            0usize,
            Vec::<u8>::new(),
            Some(goat2_secret_redaction::StreamingRedactor::new(64)),
            Some(filter),
        ),
        |(state, mut total_bytes, mut utf8_carry, mut redactor, mut filter)| async move {
            let Some(mut resp) = state else {
                let mut tail = String::new();
                if !utf8_carry.is_empty() {
                    let lossy = String::from_utf8_lossy(&utf8_carry).into_owned();
                    let lossy = match filter.as_mut() {
                        Some(f) => f.push(&lossy),
                        None => lossy,
                    };
                    if let Some(r) = redactor.as_mut() {
                        tail.push_str(&r.push(&lossy));
                    } else {
                        tail.push_str(&lossy);
                    }
                    utf8_carry.clear();
                }
                if let Some(f) = filter.take() {
                    let rest = f.finish();
                    if let Some(r) = redactor.as_mut() {
                        tail.push_str(&r.push(&rest));
                    } else {
                        tail.push_str(&rest);
                    }
                }
                if let Some(r) = redactor.take() {
                    tail.push_str(&r.finish());
                }
                return if tail.is_empty() {
                    None
                } else {
                    Some((
                        Ok::<Bytes, std::io::Error>(Bytes::from(tail)),
                        (None, total_bytes, utf8_carry, None, None),
                    ))
                };
            };
            match resp.chunk().await {
                Ok(Some(chunk)) => {
                    total_bytes = total_bytes.saturating_add(chunk.len());
                    if total_bytes > MAX_GATEWAY_RESPONSE_BYTES {
                        if let Some(last) = last_words(filter.as_mut(), redactor.take()) {
                            return Some((
                                Ok(Bytes::from(last)),
                                (None, total_bytes, Vec::new(), None, None),
                            ));
                        }
                        return Some((
                            Err(std::io::Error::other(
                                "upstream response exceeded 16 MiB cap",
                            )),
                            (None, total_bytes, Vec::new(), None, None),
                        ));
                    }
                    utf8_carry.extend_from_slice(&chunk);
                    let decoded = drain_utf8_for_redaction(&mut utf8_carry);
                    let decoded = match filter.as_mut() {
                        Some(f) => f.push(&decoded),
                        None => decoded,
                    };
                    let emitted = if decoded.is_empty() {
                        String::new()
                    } else {
                        redactor
                            .as_mut()
                            .map(|r| r.push(&decoded))
                            .unwrap_or(decoded)
                    };
                    Some((
                        Ok(Bytes::from(emitted)),
                        (Some(resp), total_bytes, utf8_carry, redactor, filter),
                    ))
                }
                Ok(None) => {
                    let mut tail = String::new();
                    if !utf8_carry.is_empty() {
                        let lossy = String::from_utf8_lossy(&utf8_carry).into_owned();
                        let lossy = match filter.as_mut() {
                            Some(f) => f.push(&lossy),
                            None => lossy,
                        };
                        if let Some(r) = redactor.as_mut() {
                            tail.push_str(&r.push(&lossy));
                        } else {
                            tail.push_str(&lossy);
                        }
                        utf8_carry.clear();
                    }
                    if let Some(f) = filter.take() {
                        let rest = f.finish();
                        if let Some(r) = redactor.as_mut() {
                            tail.push_str(&r.push(&rest));
                        } else {
                            tail.push_str(&rest);
                        }
                    }
                    if let Some(r) = redactor.take() {
                        tail.push_str(&r.finish());
                    }
                    if tail.is_empty() {
                        None
                    } else {
                        Some((
                            Ok(Bytes::from(tail)),
                            (None, total_bytes, utf8_carry, None, None),
                        ))
                    }
                }
                Err(_) => {
                    if let Some(last) = last_words(filter.as_mut(), redactor.take()) {
                        return Some((
                            Ok(Bytes::from(last)),
                            (None, total_bytes, Vec::new(), None, None),
                        ));
                    }
                    Some((
                        Err(std::io::Error::other("upstream stream ended")),
                        (None, total_bytes, Vec::new(), None, None),
                    ))
                }
            }
        },
    );
    with_head((status, headers), Body::from_stream(stream))
}
