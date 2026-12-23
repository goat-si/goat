//! The accounts a provider's cloud agents may start on, and the data folder of an added Devin account.

use goat2_contracts::ProviderAccountHealth;
use goat2_engine_acp::registry::agents::{AgentKind, agent_kind};
use goat2_engine_acp::registry::settings::Source;

use super::account_health::takes_work;
use super::account_start::AccountRefusal;
use super::*;

/// The variable that names Devin's data folder, where the CLI keeps its sign-in.
pub(super) const DEVIN_DATA_HOME: &str = "XDG_DATA_HOME";

/// Whether the instance runs Devin, from the registry or as a local command.
pub(super) fn runs_devin(instance: &ProviderInstance) -> bool {
    if instance.driver != ACP_REGISTRY {
        return false;
    }
    let settings = crate::engine::acp::registry_agent_settings_from_config(
        instance.acp_agent_id.as_deref(),
        &instance.config,
    );
    let local = settings.source == Source::Local;
    agent_kind(&settings.agent_id, &settings.command_path, local) == AgentKind::Devin
}

/// Whether a new instance needs a data folder of its own: another Devin account is already signed in at the shared one.
/// Decided once, when the instance is added, so no account moves when another one is removed.
pub(super) fn needs_own_data_home(next: &ProviderInstance, others: &[ProviderInstance]) -> bool {
    runs_devin(next) && others.iter().any(runs_devin)
}

/// Which provider instances are accounts of one cloud provider, and what they must hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CloudAccountRule {
    pub driver: &'static str,
    /// The agent behind a registry instance.
    pub registry_agent: Option<AgentKind>,
    /// The secret setting the cloud provider takes as its only credential. None: the account's own sign-in.
    pub secret_setting: Option<&'static str>,
}

impl CloudAccountRule {
    fn owns(&self, instance: &ProviderInstance) -> bool {
        instance.driver == self.driver
            && match self.registry_agent {
                None => true,
                Some(AgentKind::Devin) => runs_devin(instance),
                Some(_) => false,
            }
    }

    fn has_credential(&self, instance: &ProviderInstance) -> bool {
        self.secret_setting
            .is_none_or(|key| instance.secret_config.iter().any(|name| name == key))
    }
}

/// One account of a cloud provider. Names no email, token or path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudAccountRow {
    pub instance_id: String,
    pub display_name: Option<String>,
    pub health: ProviderAccountHealth,
    /// It holds the credential the cloud provider takes.
    pub has_credential: bool,
}

impl CloudAccountRow {
    /// Whether work that names no account may start here.
    pub fn takes_work(&self) -> bool {
        self.has_credential && takes_work(&self.health)
    }
}

fn refusal(reason: &'static str, message: String) -> AccountRefusal {
    AccountRefusal {
        reason,
        message,
        retry_at: None,
        retryable: false,
    }
}

impl Providers {
    /// The accounts of a cloud provider that are turned on and allowed on this host.
    pub fn cloud_accounts(&self, rule: &CloudAccountRule) -> Vec<CloudAccountRow> {
        let settings = self.listing_settings();
        let state = self.locked();
        state
            .instances
            .iter()
            .filter(|i| i.enabled && rule.owns(i) && self.check_instance_allowed(i).is_ok())
            .map(|i| {
                let auth = (state.probes.get(&i.instance_id))
                    .map_or_else(unknown_auth, |row| row.auth.clone());
                CloudAccountRow {
                    instance_id: i.instance_id.clone(),
                    display_name: i.display_name.clone(),
                    health: self.health_in(&state, &settings, i, &auth, None),
                    has_credential: rule.has_credential(i),
                }
            })
            .collect()
    }

    /// Whether cloud work may start on the account a person named. A limit does not refuse it, as for a thread
    /// ([Self::check_named_account]).
    pub fn check_cloud_account(
        &self,
        rule: &CloudAccountRule,
        instance_id: &str,
    ) -> Result<(), AccountRefusal> {
        let Some(instance) = self.instance(instance_id).filter(|i| rule.owns(i)) else {
            return Err(refusal(
                "account_not_found",
                format!("There is no account {instance_id} of this provider on this machine."),
            ));
        };
        if !instance.enabled {
            return Err(refusal(
                "provider_unavailable",
                format!("Account {instance_id} is turned off in settings."),
            ));
        }
        if let Err(violation) = self.check_instance_allowed(&instance) {
            return Err(refusal("provider_unavailable", violation.message));
        }
        self.check_named_account(instance_id)?;
        if !rule.has_credential(&instance) {
            return Err(refusal(
                "credential_missing",
                format!(
                    "Account {instance_id} has no API key saved. Cloud agents of this provider run on an API key only."
                ),
            ));
        }
        if rule.secret_setting.is_none() {
            self.check_signed_in(instance_id)?;
        }
        Ok(())
    }

    /// Whether a person may still read, stop or steer a session on its account. Pausing an account or turning it off ends
    /// new work only: its sessions run on at the provider and cost money until they are stopped.
    pub fn check_cloud_session_account(
        &self,
        rule: &CloudAccountRule,
        instance_id: &str,
    ) -> Result<(), AccountRefusal> {
        match self.instance(instance_id).filter(|i| rule.owns(i)) {
            Some(instance) if rule.has_credential(&instance) => Ok(()),
            Some(_) => Err(refusal(
                "credential_missing",
                format!("Account {instance_id} has no API key saved."),
            )),
            None => Err(refusal(
                "account_not_found",
                format!("The session's account {instance_id} is no longer on this machine."),
            )),
        }
    }

    /// The program, environment and private home of an account, for a step its caller already allowed.
    pub fn cloud_target(&self, instance_id: &str) -> Result<ProviderTarget, String> {
        let instance = (self.instance(instance_id))
            .ok_or_else(|| format!("provider {instance_id} is not set up in this host"))?;
        self.target_of(&instance)
    }

    /// The account of cloud work that names none, chosen as for other new work, among the accounts that hold the
    /// credential the provider takes. A provider that takes only keys uses them without asking for a default.
    pub fn select_cloud_account(&self, rule: &CloudAccountRule) -> Result<String, AccountRefusal> {
        self.select_among(rule.driver, None, rule.secret_setting.is_some(), &|i| {
            rule.owns(i) && rule.has_credential(i)
        })
    }

    /// One secret setting of an account, for the driver that sends it to its provider. Never logged or answered.
    pub fn secret_setting(&self, instance_id: &str, key: &str) -> Option<String> {
        self.locked()
            .secrets
            .get(instance_id)?
            .get(&secret_config_storage_key(key))
            .cloned()
    }
}

#[cfg(test)]
#[path = "cloud_accounts_tests.rs"]
mod tests;
