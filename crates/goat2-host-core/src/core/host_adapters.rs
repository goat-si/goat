//! Adapters the host installs on its memory service and ACP registry; moved out of `core/mod.rs` unchanged (R3-SPLIT-HOST-CORE-MCP-MOD).

use super::*;

/// Names memory files after the host's projects, threads and bots (MEM-V25-P1). Holds the host
/// weakly: the memory service it is installed on lives inside it.
pub(super) struct HostMemoryLabels(pub(super) std::sync::Weak<Inner>);

impl crate::memory::MemoryLabelResolver for HostMemoryLabels {
    fn project_names(&self) -> Vec<(String, String)> {
        let Some(inner) = self.0.upgrade() else {
            return Vec::new();
        };
        let Ok(projects) = inner.forge.projects() else {
            return Vec::new();
        };
        projects
            .list(false)
            .into_iter()
            .map(|p| (p.id.as_str().to_owned(), p.title.as_str().to_owned()))
            .collect()
    }

    fn thread_title(&self, thread_id: &str) -> Option<String> {
        let inner = self.0.upgrade()?;
        inner
            .store
            .card(&ThreadId::new(thread_id))
            .map(|card| card.title)
    }

    fn bot_name(&self, bot_id: &str) -> Option<String> {
        let inner = self.0.upgrade()?;
        let bots = inner.bot.lock_bots().unwrap_or_else(|p| p.into_inner());
        bots.iter()
            .find(|bot| bot.bot_id.as_str() == bot_id)
            .map(|bot| bot.name.clone())
    }
}

/// The providers' secrets file as the ACP registry's sign-in values store.
pub(super) struct SignInValues(pub(super) std::sync::Weak<Inner>);

impl SignInValues {
    fn host(&self) -> Result<Host, String> {
        let inner = self
            .0
            .upgrade()
            .ok_or_else(|| "GOAT 2 is stopping.".to_owned())?;
        Ok(Host { inner })
    }
}

impl crate::engine::acp::SignInEnvironment for SignInValues {
    fn store(
        &self,
        instance_id: &str,
        values: std::collections::BTreeMap<String, String>,
    ) -> Result<(), String> {
        let host = self.host()?;
        host.inner
            .providers
            .store_sign_in_environment(&host, instance_id, values)
    }
    fn forget(&self, instance_id: &str) -> Result<Vec<String>, String> {
        let host = self.host()?;
        host.inner
            .providers
            .forget_sign_in_environment(&host, instance_id)
    }
}

impl goat2_engine_api::SignInEnvironmentStore for SignInValues {
    fn store(
        &self,
        instance_id: &str,
        values: std::collections::BTreeMap<String, String>,
    ) -> Result<(), String> {
        <Self as crate::engine::acp::SignInEnvironment>::store(self, instance_id, values)
    }
    fn forget(&self, instance_id: &str) -> Result<Vec<String>, String> {
        <Self as crate::engine::acp::SignInEnvironment>::forget(self, instance_id)
    }
}

pub(super) struct RegistryUsage(pub(super) std::sync::Weak<Inner>);

impl crate::engine::acp::RegistryUsageSink for RegistryUsage {
    fn usage_epoch(&self, instance_id: &str) -> u64 {
        self.0
            .upgrade()
            .map_or(0, |inner| inner.providers.usage_epoch(instance_id))
    }
    fn record(&self, epoch: u64, usage: goat2_contracts::ProviderUsageSnapshot) {
        if let Some(inner) = self.0.upgrade() {
            let host = Host { inner };
            host.inner.providers.record_probe_usage(&host, epoch, usage);
        }
    }
    fn clear(&self, instance_id: &str, epoch: u64) {
        if let Some(inner) = self.0.upgrade() {
            let host = Host { inner };
            host.inner
                .providers
                .clear_probe_usage(&host, instance_id, epoch);
        }
    }
}
