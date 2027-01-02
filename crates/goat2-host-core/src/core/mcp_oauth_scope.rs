//! Host-side MCP OAuth gateway scope and session resolution (W4-5).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Weak};

use goat2_contracts::{
    ApprovalOrigin, BotConnectorBindings, HostSettings, ProjectMcpServerEntry, ThreadCard, ThreadId,
};
use goat2_host_mcp::oauth::{McpOAuthScope, TransferDenial};
use goat2_host_ports::connectors::{
    google_ledger::AccessPoint, provenance::build_approval_origin, scope::BotScopeEvaluator,
};
use goat2_host_ports::core::workspace_data::WorkspaceData as _;

use super::{
    Host, Inner,
    actor::{OwningBotResolution, resolve_owning_bot_status},
    google_ai_transfer::TransferRefusal,
    workspace_taint::WorkspaceSet,
};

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
        if !crate::bot::capabilities::effective_thread_capabilities(&h, &c.id).personal_vaults {
            return false;
        }
        match own {
            OwningBotResolution::NotABot => true,
            OwningBotResolution::OrphanedBot => false,
            OwningBotResolution::Found(b) => BotScopeEvaluator::allows_mount(
                server,
                &crate::mcp_servers::goat_mcp_provider_name(server),
                b.tools.as_ref(),
                b.connectors.as_ref(),
            ),
        }
    }

    fn bot_bindings(&self, id: &str) -> Option<BotConnectorBindings> {
        match self.resolve(id)?.2 {
            OwningBotResolution::Found(b) => b.connectors,
            _ => None,
        }
    }

    fn access_point(&self, thread_id: &str) -> AccessPoint {
        let Some(inner) = self.0.upgrade() else {
            return AccessPoint::default();
        };
        let id = ThreadId::from(thread_id);
        let rt = Host {
            inner: inner.clone(),
        }
        .runtime_of(&id);
        AccessPoint {
            session_generation: rt.as_ref().map(|r| r.process_generation),
            run_id: rt.and_then(|r| r.active_run),
            last_seq: inner.store.last_seq(&id),
        }
    }

    fn bot_id(&self, id: &str) -> Option<String> {
        match self.resolve(id)?.2 {
            OwningBotResolution::Found(b) => Some(b.bot_id.as_str().to_owned()),
            _ => None,
        }
    }

    fn approval_origin(&self, id: &str) -> Option<ApprovalOrigin> {
        let (_, c, own) = self.resolve(id)?;
        let bot = match own {
            OwningBotResolution::Found(b) => Some(b.name),
            _ => None,
        };
        Some(build_approval_origin(
            c.id,
            c.parent.map(|p| p.thread_id),
            bot,
        ))
    }

    fn workspace_transfer(
        &self,
        id: &str,
        connectors: &BTreeSet<String>,
        record: bool,
    ) -> Result<(), TransferDenial> {
        let inner = self.0.upgrade().ok_or_else(TransferDenial::unavailable)?;
        Host { inner }
            .running_model_refusal(&ThreadId::from(id), connectors, record)
            .map_or(Ok(()), |r| Err(r.into()))
    }

    fn connect_refusal(&self, connectors: &WorkspaceSet) -> Option<TransferRefusal> {
        match self.0.upgrade() {
            Some(inner) => Host { inner }.connect_refusal(connectors),
            None => Some(TransferRefusal::Unavailable),
        }
    }

    fn transfer_consent_withdrawn(&self) {
        if let Some(inner) = self.0.upgrade() {
            Host { inner }.stop_refused_runs();
        }
    }

    fn project_mcp_overrides(&self, id: &str) -> BTreeMap<String, ProjectMcpServerEntry> {
        self.resolve(id).map_or_else(Default::default, |(_, c, _)| {
            crate::mcp_servers::load_project_mcp_disabled_tombstones(Path::new(&c.cwd))
        })
    }
}

pub(super) fn install(host: &Host) {
    let i = &host.inner;
    if let Some(svc) = i.mcp.connectors() {
        let w = host.downgrade();
        let cb = Arc::new(move |t: &str, s: &str, m: &str| {
            w.upgrade()
                .is_some_and(|h| h.may_review_call(&t.into(), s, m))
        });
        goat2_host_ports::core::connector_auto_review::install(
            svc,
            &i.providers,
            &i.settings,
            &i.opts.data_dir,
            cb,
        );
    }
    if let Some(broker) = i.mcp.oauth() {
        broker.set_scope(Arc::new(HostOAuthScope(Arc::downgrade(i))));
        match i.mcp.connectors() {
            Some(svc) => broker.set_connectors_service(svc.clone()),
            None => broker.set_connectors_init_failed(true),
        }
    }
}

impl Host {
    pub(crate) async fn resolve_session_mcp_servers(
        &self,
        store: &crate::mcp_servers::McpServerStore,
        driver: &str,
        settings: &HostSettings,
        spec: &crate::engine::SessionSpec,
    ) -> crate::mcp_servers::ResolvedExternalMcpBundle {
        let (m, s) = (&self.inner.mcp, &self.inner.secrets);
        let gs = m.gateway_session(&spec.thread_id, &spec.mcp.url);
        let (o, c) = (m.oauth().map(Arc::as_ref), m.connectors().map(Arc::as_ref));
        let sr = Some(s.secret_reader().as_ref());
        let av = s.approval_values();
        goat2_host_mcp::oauth::resolve_session(o, c, store, driver, settings, sr, av, gs).await
    }
}
