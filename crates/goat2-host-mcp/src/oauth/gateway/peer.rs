//! Connector surface verification and Pen 2 peer MCP proxy / draft resolution methods on
//! [`McpOAuthBroker`].

use axum::http::header;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::super::McpOAuthBroker;
use super::super::credential::{ConfiguredHeader, UpstreamCredential};
use super::super::refusal_text::server_label;
use super::super::tool_lists::{ListOf, may_have_arrived};
use super::draft_send::{DraftRef, resolve_upstream_draft_for_url};
use super::stream::redacted_whole;

impl McpOAuthBroker {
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
            super::super::tools_list::DEADLINE,
            super::super::tools_list::fetch(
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
        if let Ok(raw) = serde_json::to_vec(payload) {
            let surface = format!("mcp_peer:{server}");
            let canonical = goat2_host_secrets::canonical_jsonrpc_egress_payload(&raw);
            goat2_host_secrets::scan_outbound_egress_with_receipt_key(
                &surface,
                account_id.unwrap_or("default"),
                &raw,
                &canonical,
            )
            .map_err(|hold| hold.confirmation_prompt)?;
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
}
