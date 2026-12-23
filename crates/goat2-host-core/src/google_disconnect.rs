//! What the disconnect of a Google Workspace connector (`goat2_host_ports::google_disconnect`) asks of this
//! host, and the fence it puts on threads.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::*;
use goat2_host_memory::MemoryService;
use goat2_host_ports::connectors::ConnectorService;
use goat2_host_ports::connectors::google_purge::{EngineSession, PurgeJournals};
use goat2_host_ports::google_disconnect::{GoogleDisconnect, GoogleDisconnectApi, PurgeHost};

use crate::api::Refusal;
use crate::core::Host;
use crate::core::actor::Msg;
use crate::engine::{SessionRemoval, SessionRemoved};
use crate::store::ThreadStore;

#[cfg(test)]
mod real_codex_tests;
#[cfg(test)]
mod tests;

/// How often unfinished work is tried again while the host runs.
const RESUME_EVERY: Duration = Duration::from_secs(15 * 60);

impl Host {
    /// Whether an unfinished disconnect holds this thread, or the one it is a side chat of, whose log each
    /// of its turns reads. When the connector service did not open, its
    /// journals cannot be asked, so every thread is held while one is there.
    pub(crate) fn purge_fences(&self, id: &ThreadId) -> bool {
        match self.inner.mcp.connectors() {
            Some(svc) if svc.google_purges.all().is_empty() => false,
            Some(svc) => {
                let main = self.inner.store.card(id).and_then(|card| card.side_chat_of);
                svc.google_purges.fences(id)
                    || main.is_some_and(|main| svc.google_purges.fences(&main))
            }
            None => PurgeJournals::left_in(&self.options().data_dir),
        }
    }

    /// Whether any disconnect is unfinished: a restored thread could bring its data back.
    pub(crate) fn purge_unfinished(&self) -> bool {
        match self.inner.mcp.connectors() {
            Some(svc) => !svc.google_purges.all().is_empty(),
            None => PurgeJournals::left_in(&self.options().data_dir),
        }
    }

    /// Held while a thread is forked or restored ([PurgeJournals::changes]). Ask for the fence after it.
    pub(crate) async fn purge_changes(&self) -> Option<tokio::sync::RwLockReadGuard<'_, ()>> {
        Some(
            self.inner
                .mcp
                .connectors()?
                .google_purges
                .changes
                .read()
                .await,
        )
    }

    /// Finish what a restart or a busy file interrupted: once at the start, then from time to time.
    pub(crate) fn spawn_google_purge_resume(&self) {
        let host = self.clone();
        let task = tokio::spawn(async move {
            loop {
                host.resume_google_purges().await;
                tokio::time::sleep(RESUME_EVERY).await;
            }
        });
        self.track(&task);
    }

    fn google_disconnect(&self) -> GoogleDisconnect {
        GoogleDisconnect(Arc::new(self.clone()))
    }

    pub(crate) async fn resume_google_purges(&self) {
        self.google_disconnect().resume().await;
    }
}

#[async_trait]
impl GoogleDisconnectApi for Host {
    async fn preview(&self, connector_id: &str) -> Result<GoogleDisconnectPreview, Refusal> {
        self.google_disconnect().preview(connector_id).await
    }

    async fn purge(&self, connector_id: &str) -> Result<GoogleDisconnectResult, Refusal> {
        self.google_disconnect().purge(connector_id).await
    }
}

#[async_trait]
impl PurgeHost for Host {
    fn store(&self) -> Arc<dyn ThreadStore> {
        self.inner.store.clone()
    }

    fn connectors(&self) -> Option<Arc<ConnectorService>> {
        self.inner.mcp.connectors().cloned()
    }

    fn data_dir(&self) -> PathBuf {
        self.options().data_dir.clone()
    }

    fn memory(&self) -> Arc<MemoryService> {
        self.inner.secrets.memory().clone()
    }

    async fn sign_out(&self, server: &str) -> Result<(), McpOAuthErrorCode> {
        match self.inner.mcp.oauth() {
            Some(oauth) => oauth.revoke(server).await,
            None => Ok(()),
        }
    }

    fn remove_server(&self, name: &str) -> Result<(), String> {
        let servers = self
            .inner
            .mcp
            .mcp_servers()
            .as_ref()
            .map_err(Clone::clone)?;
        match servers.remove(&self.inner.settings, name) {
            Ok(()) | Err(crate::mcp_servers::McpServerError::NotFound(_)) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }

    async fn stop(&self, id: &ThreadId, clear: bool) -> Result<(), Refusal> {
        crate::core::commands::ask(self, id, |reply| Msg::StopForPurge { clear, reply }).await
    }

    fn forget_text(&self, id: &ThreadId, epoch: &Epoch) {
        self.runtime_update(id, |rt| {
            rt.last_answer.clear();
            rt.report = None;
        });
        self.reset_live(id, epoch.clone());
        self.publish_refreshed(id);
    }

    fn wake(&self, id: &ThreadId) {
        self.send(id, Msg::Tick);
    }

    async fn remove_session(&self, session: &EngineSession) -> Result<SessionRemoved, String> {
        let (factory, target, _) = self
            .inner
            .providers
            .factory_for_start(&session.instance_id)?;
        factory
            .remove_session(SessionRemoval {
                session: session.engine_ref.clone(),
                target,
                history: session.history.clone(),
            })
            .await
            .map_err(|e| e.to_string())
    }
}
