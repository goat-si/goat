//! The host side of the MCP OAuth gateway (W4-5): resolving a session's external MCP servers
//! through the broker, and the scope check. A thread may use an OAuth-connected
//! server only while its capability ceiling includes personal vaults (as for every external MCP
//! server) and, for a bot's thread, only when the bot's `tools.mcpServers` allowlist names the
//! server. An orphaned bot's thread is refused. The broker asks at session start and on every
//! gateway call.

use std::sync::{Arc, Weak};

use goat2_contracts::ThreadId;
use goat2_host_mcp::oauth::McpOAuthScope;

use super::actor::{OwningBotResolution, resolve_owning_bot_status};
use super::{Host, Inner};

struct HostOAuthScope(Weak<Inner>);

impl McpOAuthScope for HostOAuthScope {
    fn allows(&self, thread_id: &str, server: &str) -> bool {
        let Some(inner) = self.0.upgrade() else {
            return false;
        };
        let host = Host { inner };
        let id = ThreadId::from(thread_id);
        let Some(card) = host.inner.store.card(&id) else {
            return false;
        };
        if !crate::bot::capabilities::effective_thread_capabilities(&host, &id).personal_vaults {
            return false;
        }
        match resolve_owning_bot_status(&host, &card) {
            OwningBotResolution::NotABot => true,
            OwningBotResolution::OrphanedBot => false,
            OwningBotResolution::Found(bot) => {
                let provider = crate::mcp_servers::goat_mcp_provider_name(server);
                goat2_host_ports::connectors::scope::BotScopeEvaluator::allows_mount(
                    server,
                    &provider,
                    bot.tools.as_ref(),
                    bot.connectors.as_ref(),
                )
            }
        }
    }

    fn bot_bindings(&self, thread_id: &str) -> Option<goat2_contracts::BotConnectorBindings> {
        let host = Host {
            inner: self.0.upgrade()?,
        };
        let card = host.inner.store.card(&ThreadId::from(thread_id))?;
        match resolve_owning_bot_status(&host, &card) {
            OwningBotResolution::Found(bot) => bot.connectors,
            _ => None,
        }
    }

    fn approval_origin(&self, thread_id: &str) -> Option<goat2_contracts::ApprovalOrigin> {
        let host = Host {
            inner: self.0.upgrade()?,
        };
        let id = ThreadId::from(thread_id);
        let card = host.inner.store.card(&id)?;
        let parent_thread_id = card.parent.as_ref().map(|p| p.thread_id.clone());
        let bot_name = match resolve_owning_bot_status(&host, &card) {
            OwningBotResolution::Found(bot) => Some(bot.name),
            _ => None,
        };
        let depth = if parent_thread_id.is_some() { 1 } else { 0 };
        let role = if parent_thread_id.is_some() {
            "subagent"
        } else if bot_name.is_some() {
            "bot"
        } else {
            "agent"
        };
        Some(goat2_contracts::ApprovalOrigin {
            thread_id: id,
            parent_thread_id,
            bot_name,
            role: Some(role.to_owned()),
            depth,
        })
    }
}

/// Installs the scope check and connector service on the host's broker.
pub(super) fn install(host: &Host) {
    if let Some(broker) = host.inner.mcp.oauth() {
        broker.set_scope(Arc::new(HostOAuthScope(Arc::downgrade(&host.inner))));
        if let Some(svc) = host.inner.mcp.connectors() {
            broker.set_connectors_service(svc.clone());
        }
    }
}

impl Host {
    /// A session's external MCP servers, OAuth-connected ones routed through the gateway.
    pub(crate) async fn resolve_session_mcp_servers(
        &self,
        store: &crate::mcp_servers::McpServerStore,
        driver_kind: &str,
        settings: &goat2_contracts::HostSettings,
        spec: &crate::engine::SessionSpec,
    ) -> crate::mcp_servers::ResolvedExternalMcpBundle {
        goat2_host_mcp::oauth::resolve_session(
            self.inner.mcp.oauth().map(|b| b.as_ref()),
            self.inner.mcp.connectors().map(|c| c.as_ref()),
            store,
            driver_kind,
            settings,
            Some(self.inner.secrets.secret_reader().as_ref()),
            self.inner.secrets.approval_values(),
            self.inner
                .mcp
                .gateway_session(&spec.thread_id, &spec.mcp.url),
        )
        .await
    }
}
