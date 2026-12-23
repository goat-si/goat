//! Host-side MCP OAuth gateway scope and session resolution (W4-5).

use std::sync::{Arc, Weak};

use goat2_contracts::{ApprovalOrigin, BotConnectorBindings, ThreadCard, ThreadId};
use goat2_host_mcp::oauth::{McpOAuthScope, TransferDenial};
use goat2_host_ports::connectors::{provenance::build_approval_origin, scope::BotScopeEvaluator};

use super::actor::{OwningBotResolution, resolve_owning_bot_status};
use super::{Host, Inner};

struct HostOAuthScope(Weak<Inner>);

impl HostOAuthScope {
    fn resolve(&self, id: &str) -> Option<(Host, ThreadCard, OwningBotResolution)> {
        let host = Host {
            inner: self.0.upgrade()?,
        };
        let card = host.inner.store.card(&ThreadId::from(id))?;
        let owning = resolve_owning_bot_status(&host, &card);
        Some((host, card, owning))
    }
}

impl McpOAuthScope for HostOAuthScope {
    fn allows(&self, thread_id: &str, server: &str) -> bool {
        let Some((h, c, own)) = self.resolve(thread_id) else {
            return false;
        };
        let cap = crate::bot::capabilities::effective_thread_capabilities(&h, &c.id);
        if !cap.personal_vaults {
            return false;
        }
        match own {
            OwningBotResolution::NotABot => true,
            OwningBotResolution::OrphanedBot => false,
            OwningBotResolution::Found(b) => {
                let p = crate::mcp_servers::goat_mcp_provider_name(server);
                BotScopeEvaluator::allows_mount(server, &p, b.tools.as_ref(), b.connectors.as_ref())
            }
        }
    }

    fn bot_bindings(&self, thread_id: &str) -> Option<BotConnectorBindings> {
        match self.resolve(thread_id)?.2 {
            OwningBotResolution::Found(bot) => bot.connectors,
            _ => None,
        }
    }

    fn bot_id(&self, thread_id: &str) -> Option<String> {
        match self.resolve(thread_id)?.2 {
            OwningBotResolution::Found(bot) => Some(bot.bot_id.as_str().to_owned()),
            _ => None,
        }
    }

    fn approval_origin(&self, thread_id: &str) -> Option<ApprovalOrigin> {
        let (_, c, own) = self.resolve(thread_id)?;
        let bot = match own {
            OwningBotResolution::Found(b) => Some(b.name),
            _ => None,
        };
        let parent = c.parent.as_ref().map(|p| p.thread_id.clone());
        Some(build_approval_origin(c.id, parent, bot))
    }

    fn workspace_transfer(
        &self,
        thread_id: &str,
        connectors: &std::collections::BTreeSet<String>,
        record: bool,
    ) -> Result<(), TransferDenial> {
        let inner = self.0.upgrade().ok_or_else(TransferDenial::unavailable)?;
        Host { inner }
            .running_model_refusal(&ThreadId::from(thread_id), connectors, record)
            .map_or(Ok(()), |refusal| Err(refusal.into()))
    }
}

pub(super) fn install(host: &Host) {
    if let Some(svc) = host.inner.mcp.connectors() {
        let weak = host.downgrade();
        goat2_host_ports::core::connector_auto_review::install(
            svc,
            &host.inner.providers,
            &host.inner.settings,
            &host.inner.opts.data_dir,
            Arc::new(move |thread, server, model| {
                weak.upgrade()
                    .is_some_and(|host| host.may_review_call(&thread.into(), server, model))
            }),
        );
    }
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
        driver: &str,
        settings: &goat2_contracts::HostSettings,
        spec: &crate::engine::SessionSpec,
    ) -> crate::mcp_servers::ResolvedExternalMcpBundle {
        let (m, s) = (&self.inner.mcp, &self.inner.secrets);
        let gs = m.gateway_session(&spec.thread_id, &spec.mcp.url);
        let (oauth, conn) = (m.oauth().map(Arc::as_ref), m.connectors().map(Arc::as_ref));
        let sr = Some(s.secret_reader().as_ref());
        goat2_host_mcp::oauth::resolve_session(
            oauth,
            conn,
            store,
            driver,
            settings,
            sr,
            s.approval_values(),
            gs,
        )
        .await
    }
}
