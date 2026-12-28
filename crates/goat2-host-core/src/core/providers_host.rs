//! `Host` as the host of `goat2_host_engines::providers::Providers` (PART_HOT_W2 W2-engines).

use std::path::PathBuf;
use std::sync::Arc;

use goat2_contracts::ThreadId;
use goat2_host_engines::{ProvidersHost, SigninLink};

use super::Host;
use crate::skills::provider::list_for_provider;
use crate::store::ThreadStore;

#[async_trait::async_trait]
impl ProvidersHost for Host {
    fn track(&self, task: &tokio::task::JoinHandle<()>) {
        Host::track(self, task);
    }

    fn publish_refreshed(&self, id: &ThreadId) -> bool {
        Host::publish_refreshed(self, id)
    }

    fn signin_links(&self) -> Vec<SigninLink> {
        Host::signin_links(self)
    }

    fn store(&self) -> &Arc<dyn ThreadStore> {
        Host::store(self)
    }

    fn providers(&self) -> &crate::providers::Providers {
        &self.inner.providers
    }

    fn sandbox_gate_reason(&self) -> Option<String> {
        self.inner.screen.sandbox_probe().gate_reason()
    }

    fn plan_mode_enabled(&self) -> bool {
        self.inner.opts.plan_mode_enabled
    }

    async fn host_skills(
        &self,
        driver: &str,
        cwd: Option<&str>,
    ) -> Vec<goat2_contracts::ServerProviderSkill> {
        host_skills(self, driver, cwd).await
    }

    fn skills_home_dir(&self) -> Option<PathBuf> {
        self.inner.opts.skills_home_dir.clone()
    }

    async fn auth_transition_sessions(
        &self,
        instance_id: &str,
        mode: goat2_host_engines::AuthStopMode,
    ) -> goat2_host_engines::AuthSessionStopReport {
        Host::auth_transition_sessions(self, instance_id, mode).await
    }

    async fn restart_stale_sessions(&self, instance_id: &str) -> usize {
        Host::restart_stale_sessions(self, instance_id).await
    }

    fn clone_host(&self) -> Arc<dyn ProvidersHost> {
        Arc::new(self.clone())
    }
}

// Moved from providers/mod.rs: it reads the host's skill roots, settings and options.
/// The skills a thread on `driver` can name with `$` in `cwd` (goat2-host-skills provider.rs).
async fn host_skills(
    host: &Host,
    driver: &str,
    cwd: Option<&str>,
) -> Vec<goat2_contracts::ServerProviderSkill> {
    let (skills, settings) = (host.inner.skills.clone(), host.inner.settings.get());
    let home = host.inner.opts.skills_home_dir.clone();
    let (driver, cwd) = (driver.to_owned(), cwd.map(PathBuf::from));
    tokio::task::spawn_blocking(move || {
        list_for_provider(
            &skills,
            &settings.disabled_global_skills,
            &settings.disabled_built_in_skills,
            home.as_deref(),
            cwd.as_deref(),
            &driver,
        )
    })
    .await
    .unwrap_or_else(|error| {
        tracing::warn!(%error, "provider skill listing stopped");
        Vec::new()
    })
}
