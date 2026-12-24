//! The accounts a provider's cloud agents may start on, and the data folder of an added Devin account.

use goat2_contracts::{HostSettings, ProviderAccountHealth};
use goat2_engine_acp::registry::agents::{AgentKind, agent_kind};
use goat2_engine_acp::registry::settings::Source;

use super::account_health::{
    AccountCandidate, AccountFacts, CooldownBook, choose, evaluate, is_limit, takes_work,
};
use super::account_select::now_ms;
use super::account_start::{AccountRefusal, refuse_paused};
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
        // In this mode Antigravity stores a Google Cloud key in the same setting, which the Gemini API refuses.
        let of_google_cloud = instance.driver == crate::engine::acp::ANTIGRAVITY
            && auth_method(instance) == Some("agent-platform");
        self.secret_setting.is_none_or(|key| {
            !of_google_cloud && instance.secret_config.iter().any(|name| name == key)
        })
    }
}

fn auth_method(instance: &ProviderInstance) -> Option<&str> {
    (instance.config.get(settings::AUTH_METHOD)).map(String::as_str)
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
    /// The health of an account for the provider's cloud. One that takes only a key asks neither the account's program
    /// nor that program's sign-in, so a signed-out, limited or missing program closes nothing. What the program learned
    /// for good about the key holds when it runs on the same key.
    fn cloud_health(
        &self,
        state: &State,
        settings: &HostSettings,
        rule: &CloudAccountRule,
        instance: &ProviderInstance,
    ) -> ProviderAccountHealth {
        let id = instance.instance_id.as_str();
        if rule.secret_setting.is_none() {
            let auth = (state.probes.get(id)).map_or_else(unknown_auth, |row| row.auth.clone());
            return self.health_in(state, settings, instance, &auth, None);
        }
        let facts = AccountFacts {
            driver: &instance.driver,
            instance_id: id,
            paused: (settings.paused_accounts.get(&instance.driver))
                .is_some_and(|ids| ids.iter().any(|paused| paused == id)),
            signed_out: false,
            usage: None,
            allow_extra_credits: false,
            duplicate_of: None,
            model: None,
            now_ms: now_ms(),
        };
        let mut health = if auth_method(instance) == Some("gemini-api-key") {
            evaluate(&state.health, &facts)
        } else {
            evaluate(&CooldownBook::default(), &facts)
        };
        if health.closed_reason.as_ref().is_some_and(is_limit) {
            health = evaluate(&CooldownBook::default(), &facts);
        }
        let generation = state.health.generation(id);
        health.credential_generation = (generation > 0).then_some(generation);
        health
    }

    /// The accounts of a cloud provider that are turned on and allowed on this host.
    pub fn cloud_accounts(&self, rule: &CloudAccountRule) -> Vec<CloudAccountRow> {
        let settings = self.listing_settings();
        let state = self.locked();
        state
            .instances
            .iter()
            .filter(|i| i.enabled && rule.owns(i) && self.check_instance_allowed(i).is_ok())
            .map(|i| CloudAccountRow {
                instance_id: i.instance_id.clone(),
                display_name: i.display_name.clone(),
                health: self.cloud_health(&state, &settings, rule, i),
                has_credential: rule.has_credential(i),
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
        if rule.secret_setting.is_some() {
            let settings = self.listing_settings();
            refuse_paused(&settings, &instance)?;
            let health = self.cloud_health(&self.locked(), &settings, rule, &instance);
            Self::refuse_closed(instance_id, health)?;
        } else {
            self.check_named_account(instance_id)?;
        }
        if !rule.has_credential(&instance) {
            return Err(refusal(
                "credential_missing",
                format!(
                    "Account {instance_id} has no API key saved that this provider's cloud takes. Its cloud agents run on an API key only."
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
    /// credential the provider takes. A provider that takes only keys uses them without asking for a default, and
    /// whatever state their program is in ([Self::cloud_health]).
    pub fn select_cloud_account(&self, rule: &CloudAccountRule) -> Result<String, AccountRefusal> {
        if rule.secret_setting.is_none() {
            return self.select_among(rule.driver, None, &|i| rule.owns(i));
        }
        let candidates: Vec<_> = (self.cloud_accounts(rule).into_iter())
            .filter(|row| row.has_credential)
            .map(|row| AccountCandidate {
                instance_id: row.instance_id,
                health: row.health,
                api_key: true,
                being_checked: false,
                offers_model: true,
            })
            .collect();
        let settings = self.listing_settings();
        let default = settings.driver_default_accounts.get(rule.driver);
        let order = settings.provider_account_order.get(rule.driver);
        let decision = choose(
            default.map_or(rule.driver, String::as_str),
            order.map_or(&[][..], Vec::as_slice),
            &candidates,
            false,
            settings.automatic_account_switching,
            |_| true,
        );
        self.selected_account(rule.driver, None, decision)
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
