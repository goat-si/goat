//! What the providers ask of the ACP registry, which `engine::acp` implements.

use std::sync::Arc;

use goat2_contracts::AcpRegistryUrlAuthAction;

use super::{ACP_REGISTRY, ProviderInstance, Providers, State};
use crate::engine::EngineFactory;
use crate::skills::{ActiveHarness, skill_source_for_driver};

/// The answer of [RegistryAgents::installed_command]: a program and its arguments, or why there is none.
pub type InstalledCommand<'a> =
    std::pin::Pin<Box<dyn Future<Output = Result<crate::engine::LaunchSpec, String>> + Send + 'a>>;

/// Where `acpRegistry` instances get their factory, one per agent id (built in `engine::acp`).
pub trait RegistryAgents: Send + Sync {
    fn factory(&self, agent_id: &str) -> Arc<dyn EngineFactory>;
    /// Whether `agent_id` is a well-formed registry agent id.
    fn valid_agent_id(&self, agent_id: &str) -> bool;
    /// The instance's sign-in waiting for the person's consent (v1 `auth.action`).
    fn url_auth_action(&self, instance_id: &str) -> Option<AcpRegistryUrlAuthAction>;
    /// The setup flags of instance `instance_id` of agent `agent_id` (v1 builds one driver per
    /// instance, so two instances of one agent never share them).
    fn setup(&self, agent_id: &str, instance_id: &str) -> goat2_contracts::ProviderSetup;
    /// Forget the instance's setup flags (a turned-off instance cannot sign in, v1
    /// driverSnapshots.ts:71-78).
    fn clear_setup(&self, agent_id: &str, instance_id: &str);
    /// The factory for one `acpRegistry` instance (registry agent, local preset, or custom local
    /// command). Defaults to looking up by `acp_agent_id`.
    fn factory_for_instance(&self, instance: &ProviderInstance) -> Option<Arc<dyn EngineFactory>> {
        let agent_id = instance.acp_agent_id.as_deref().filter(|a| !a.is_empty())?;
        Some(self.factory(agent_id))
    }
    /// Record or update an `acpRegistry` instance's settings (source, commandPath, commandArgs,
    /// authMethodId, distribution, readMiniMaxCodeQuota).
    fn sync_instance(&self, _instance: &ProviderInstance) {}
    /// Setup flags for one `acpRegistry` instance (works for both registry and local commands).
    fn setup_for_instance(&self, instance: &ProviderInstance) -> goat2_contracts::ProviderSetup {
        self.setup(
            instance.acp_agent_id.as_deref().unwrap_or_default(),
            &instance.instance_id,
        )
    }
    /// Forget setup flags for one `acpRegistry` instance.
    fn clear_setup_for_instance(&self, instance: &ProviderInstance) {
        self.clear_setup(
            instance.acp_agent_id.as_deref().unwrap_or_default(),
            &instance.instance_id,
        );
    }
    /// The program and arguments the instance's agent starts with now, for a caller that runs the program itself. Installs nothing.
    fn installed_command<'a>(&'a self, _instance: &'a ProviderInstance) -> InstalledCommand<'a> {
        Box::pin(async { Err("This account has no program of its own.".to_owned()) })
    }
    /// Forget cached per-instance registry settings, setup, and quota state on delete.
    fn remove_instance(&self, instance: &ProviderInstance) {
        self.clear_setup_for_instance(instance);
    }
}

impl ProviderInstance {
    /// The driver as goat2-host-skills names it: a registry agent goes by its own id, so the folders
    /// of its harness are searched first.
    pub(super) fn harness_driver(&self) -> String {
        match self.acp_agent_id.as_deref().map(str::trim) {
            Some(agent) if self.driver == ACP_REGISTRY && !agent.is_empty() => {
                format!("{ACP_REGISTRY}:{agent}")
            }
            _ => self.driver.clone(),
        }
    }
}

/// [ProviderInstance::harness_driver] of a saved instance.
pub(super) fn harness_driver_of(state: &State, instance_id: &str) -> Option<String> {
    let mut instances = state.instances.iter();
    let instance = instances.find(|i| i.instance_id == instance_id)?;
    Some(instance.harness_driver())
}

impl Providers {
    /// The harness a thread on this account runs, for the order its skills are searched in.
    pub fn harness_of(&self, instance_id: &str) -> Option<ActiveHarness> {
        skill_source_for_driver(&self.instance(instance_id)?.harness_driver())
    }

    /// The program and arguments of an acpRegistry account, installed or set by a person. Installs nothing.
    pub async fn agent_command(
        &self,
        instance_id: &str,
    ) -> Result<crate::engine::LaunchSpec, String> {
        let instance = self
            .instance(instance_id)
            .filter(|i| i.driver == ACP_REGISTRY);
        match (self.registry.get(), instance) {
            (Some(registry), Some(instance)) => registry.installed_command(&instance).await,
            _ => Err("This account has no program of its own.".into()),
        }
    }
}
