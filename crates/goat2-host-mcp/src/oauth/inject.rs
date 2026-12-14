//! Session injection: the host resolves a session's external MCP servers here, and every HTTP
//! server with an OAuth record is handed to the engine as the gateway instead of the server.
//!
//! HTTP-capable engines (Codex, Claude, Cursor, OpenCode, Pi, ...) get
//! `http://127.0.0.1:<port>/mcp/gateway/<name>` with a gateway bearer. Engines without HTTP MCP
//! (the ACP family) get the same entry; their driver runs it through `goat2-acp-mcp-bridge`
//! (`goat2_contracts::is_goat_mcp_gateway_url`). The upstream token never enters the session spec.

use std::collections::BTreeSet;
use std::sync::Arc;

use goat2_contracts::{HostSettings, MCP_OAUTH_GATEWAY_PREFIX, McpServerConfig};
use goat2_engine_api::ExternalMcpTransport;
use goat2_host_gateway::mcp_servers::{McpServerStore, ResolvedExternalMcpBundle};
use goat2_host_secrets::ReferenceReader;
use goat2_host_secrets::approval_values::ApprovalValues;

use super::{McpOAuthBroker, RecordExt};

/// The session the servers are resolved for.
#[derive(Debug, Clone, Copy)]
pub struct GatewaySession<'a> {
    pub thread_id: &'a str,
    /// The host's MCP endpoint (`http://127.0.0.1:<port>/mcp`); the gateway shares its origin.
    pub mcp_url: &'a str,
}

/// `<origin of mcp_url>/mcp/gateway/<name>`.
pub fn gateway_url(mcp_url: &str, name: &str) -> Option<String> {
    let mut url = url::Url::parse(mcp_url).ok()?;
    if url.scheme() != "http" {
        return None;
    }
    url.set_path(&format!("{MCP_OAUTH_GATEWAY_PREFIX}{name}"));
    url.set_query(None);
    url.set_fragment(None);
    let out = url.to_string();
    goat2_contracts::is_goat_mcp_gateway_url(&out).then_some(out)
}

impl McpOAuthBroker {
    /// Configured HTTP servers holding an OAuth record for their current URL OR registered as
    /// managed HTTP connectors (so every managed HTTP connector passes through host policy,
    /// scoping, Draft->Send approval, and response redaction).
    pub fn gateway_servers(&self, settings: &HostSettings) -> BTreeSet<String> {
        let connectors = self.connectors_service();
        settings
            .mcp_servers
            .iter()
            .filter_map(|(name, cfg)| match cfg {
                McpServerConfig::Http { url, .. } => {
                    let acct_prefix = format!("{name}#account-");
                    let has_oauth = matches!(
                        self.store.load(name),
                        Ok(Some(rec)) if rec.resource_for(url)
                    ) || self
                        .store
                        .indexed_servers()
                        .ok()
                        .is_some_and(|keys| {
                            keys.iter().any(|k| {
                                k.starts_with(&acct_prefix)
                                    && matches!(self.store.load(k), Ok(Some(rec)) if rec.resource_for(url))
                            })
                        });
                    let is_managed_connector = connectors
                        .as_ref()
                        .and_then(|svc| svc.registry.get(name))
                        .is_some();
                    (has_oauth || is_managed_connector).then(|| name.clone())
                }
                McpServerConfig::Stdio { .. } => None,
            })
            .collect()
    }

    /// Resolves a session's external MCP servers and routes the OAuth-connected ones through the
    /// gateway. A server the thread's scope refuses is left out; so is one whose gateway address
    /// cannot be built. Each gateway token is registered with the approval values so approval
    /// prompts never show it.
    pub async fn resolve_session(
        &self,
        store: &McpServerStore,
        driver_kind: &str,
        settings: &HostSettings,
        secret_reader: Option<&dyn ReferenceReader>,
        approval_values: &Arc<ApprovalValues>,
        session: GatewaySession<'_>,
    ) -> ResolvedExternalMcpBundle {
        let gateway = self.gateway_servers(settings);
        let mut bundle = store
            .resolve_for_driver_kind_with_gateway(
                driver_kind,
                settings,
                secret_reader,
                approval_values,
                &gateway,
            )
            .await;
        let mut guards = Vec::new();
        let connectors_svc = self.connectors_service();
        let bot_bindings = self.bot_bindings_for(session.thread_id);
        bundle.servers.retain_mut(|server| {
            // Universal host scope enforcement: any server excluded by BotTools or BotConnectorBindings
            // is omitted from the session mount regardless of transport.
            if !self.scope_allows(session.thread_id, &server.name) {
                tracing::debug!(server = %server.name, "external MCP server outside this thread's scope");
                return false;
            }
            if !gateway.contains(&server.name) {
                // P1-4: Direct unmediated mounts (e.g. managed stdio connectors like `apple-apps`
                // or non-gateway transports) MUST NOT bypass host-enforced connector policies:
                // refuse direct mount when the connector is disabled/pending, requires Draft->Send
                // approval, or the bot has narrowed connector access (ReadOnly/Off/account/tool limits).
                if let Some(svc) = &connectors_svc
                    && let Some(rec) = svc.registry.get(&server.name)
                {
                    if !rec.enabled
                        || rec.onboarding_state
                            == goat2_contracts::ConnectorOnboardingState::PendingApproval
                    {
                        return false;
                    }
                    if matches!(
                        rec.spec,
                        goat2_contracts::ConnectorTierSpec::Mcp {
                            requires_draft_to_send_approval: true,
                            ..
                        }
                    ) {
                        return false;
                    }
                    if let Some(ref bindings) = bot_bindings {
                        let grant = bindings.connectors.get(&server.name);
                        let effective = grant.map(|g| g.access).unwrap_or(bindings.default_access);
                        let has_sub_limits = grant.is_some_and(|g| {
                            g.allowed_accounts.is_some() || g.allowed_tools.is_some()
                        });
                        if effective != goat2_contracts::ConnectorAccessLevel::ReadWrite
                            || has_sub_limits
                        {
                            tracing::debug!(
                                server = %server.name,
                                "omitting direct stdio/non-gateway managed connector under restricted bot scope"
                            );
                            return false;
                        }
                    }
                }
                return true;
            }
            let ExternalMcpTransport::Http { url, headers } = &server.transport else {
                return true;
            };
            let Some(gateway_url) = gateway_url(session.mcp_url, &server.name) else {
                tracing::warn!(server = %server.name, "no host MCP endpoint for the OAuth gateway; leaving the server out");
                return false;
            };
            let token = self.mint_gateway_token(session.thread_id, &server.name, url, headers);
            if let Some(guard) = approval_values.register(&token) {
                guards.push(guard);
            }
            server.transport = ExternalMcpTransport::Http {
                url: gateway_url,
                headers: [("Authorization".to_owned(), format!("Bearer {token}"))].into(),
            };
            true
        });
        bundle.approval_guards.extend(guards);
        bundle
    }
}

/// The host's single entry for a session's external MCP servers: through the broker when it is
/// open, otherwise the plain resolution (no server is routed through the gateway).
pub async fn resolve_session(
    broker: Option<&McpOAuthBroker>,
    store: &McpServerStore,
    driver_kind: &str,
    settings: &HostSettings,
    secret_reader: Option<&dyn ReferenceReader>,
    approval_values: &Arc<ApprovalValues>,
    session: GatewaySession<'_>,
) -> ResolvedExternalMcpBundle {
    match broker {
        Some(broker) => {
            broker
                .resolve_session(
                    store,
                    driver_kind,
                    settings,
                    secret_reader,
                    approval_values,
                    session,
                )
                .await
        }
        None => {
            store
                .resolve_for_driver_kind(driver_kind, settings, secret_reader, approval_values)
                .await
        }
    }
}
