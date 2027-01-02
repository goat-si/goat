//! Host-side live draft resolution and human-approved Draft-to-Send execution on
//! [`McpOAuthBroker`].

use axum::http::header;
use serde_json::{Value, json};

use super::super::McpOAuthBroker;
use super::super::credential::{ConfiguredHeader, UpstreamCredential};
use super::super::tool_lists::may_have_arrived;
use super::stream::{MAX_MCP_AUX_RESPONSE_BYTES, read_bounded_bytes};

/// The draft a send names, and the shared Outlook mailbox it is in.
pub(super) struct DraftRef<'a> {
    pub(super) draft_id: &'a str,
    pub(super) mailbox: Option<&'a str>,
}

/// Host-side live resolution of a Gmail draft referenced by `draftId` so the human approval card
/// and effective payload hash bind the REAL draft recipients/Bcc/body/attachments rather than
/// caller-supplied metadata. Rejects `isError: true`, JSON-RPC errors, and non-draft results
/// fail-closed (`None`).
pub(super) async fn resolve_upstream_draft_for_url(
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

impl McpOAuthBroker {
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
        let surface = format!("mcp_draft_send:{server}");
        let canonical = goat2_host_secrets::canonical_jsonrpc_egress_payload(&dispatch.body_bytes);
        goat2_host_secrets::scan_outbound_egress_with_receipt_key(
            &surface,
            &dispatch.thread_id,
            &dispatch.body_bytes,
            &canonical,
        )
        .map_err(|hold| hold.confirmation_prompt)?;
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
}
