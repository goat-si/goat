//! Host-side MCP OAuth gateway scope and session resolution (W4-5).

use std::sync::{Arc, Weak};

use goat2_contracts::{ApprovalOrigin, BotConnectorBindings, ThreadCard, ThreadId};
use goat2_host_mcp::oauth::McpOAuthScope;
use goat2_host_ports::connectors::provenance::build_approval_origin;
use goat2_host_ports::connectors::scope::BotScopeEvaluator;

use super::actor::{OwningBotResolution, resolve_owning_bot_status};
use super::{Host, Inner};

struct HostOAuthScope(Weak<Inner>);

impl HostOAuthScope {
    fn resolve(&self, thread_id: &str) -> Option<(Host, ThreadCard, OwningBotResolution)> {
        let host = Host {
            inner: self.0.upgrade()?,
        };
        let card = host.inner.store.card(&ThreadId::from(thread_id))?;
        let owning = resolve_owning_bot_status(&host, &card);
        Some((host, card, owning))
    }
}

impl McpOAuthScope for HostOAuthScope {
    fn allows(&self, thread_id: &str, server: &str) -> bool {
        let Some((host, card, owning)) = self.resolve(thread_id) else {
            return false;
        };
        if !crate::bot::capabilities::effective_thread_capabilities(&host, &card.id).personal_vaults
        {
            return false;
        }
        match owning {
            OwningBotResolution::NotABot => true,
            OwningBotResolution::OrphanedBot => false,
            OwningBotResolution::Found(bot) => {
                let p = crate::mcp_servers::goat_mcp_provider_name(server);
                BotScopeEvaluator::allows_mount(
                    server,
                    &p,
                    bot.tools.as_ref(),
                    bot.connectors.as_ref(),
                )
            }
        }
    }

    fn bot_bindings(&self, thread_id: &str) -> Option<BotConnectorBindings> {
        match self.resolve(thread_id)?.2 {
            OwningBotResolution::Found(bot) => bot.connectors,
            _ => None,
        }
    }

    fn approval_origin(&self, thread_id: &str) -> Option<ApprovalOrigin> {
        let (_, card, owning) = self.resolve(thread_id)?;
        let bot = match owning {
            OwningBotResolution::Found(b) => Some(b.name),
            _ => None,
        };
        let parent = card.parent.as_ref().map(|p| p.thread_id.clone());
        Some(build_approval_origin(card.id, parent, bot))
    }
}

pub(super) fn install(host: &Host) {
    if let Some(broker) = host.inner.mcp.oauth() {
        broker.set_scope(Arc::new(HostOAuthScope(Arc::downgrade(&host.inner))));
        match host.inner.mcp.connectors() {
            Some(svc) => broker.set_connectors_service(svc.clone()),
            None => broker.set_connectors_init_failed(true),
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
