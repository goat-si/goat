//! The account of new work: a named one is checked, an omitted one is chosen.

use goat2_contracts::AccountSelector;
#[cfg(test)]
use goat2_engine_api::AccountSignal;

#[cfg(test)]
use super::account_health::classify;
use super::account_health::is_limit;
use super::*;

/// Why new work cannot start on an account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountRefusal {
    pub reason: &'static str,
    pub message: String,
    /// When the first closed account opens again, if that is known.
    pub retry_at: Option<String>,
}

impl Providers {
    /// Whether new work may name this account. Only a pause refuses it: a limit may have ended meanwhile, and
    /// a person who names a paid key means it. Read from the settings, because the health of a paused account
    /// can show another reason first.
    pub fn check_named_account(&self, instance_id: &str) -> Result<(), AccountRefusal> {
        let Some(instance) = self.instance(instance_id) else {
            return Ok(());
        };
        let paused = self
            .listing_settings()
            .paused_accounts
            .get(&instance.driver)
            .is_some_and(|ids| ids.iter().any(|id| id == instance_id));
        if !paused {
            return Ok(());
        }
        Err(AccountRefusal {
            reason: "account_paused",
            message: format!(
                "Account {instance_id} is paused, so no new work starts on it. Resume it with provider.update (paused: false) or name another account."
            ),
            retry_at: None,
        })
    }

    /// The provider that instance_id runs, for work that inherits it without naming an account. None for an
    /// unknown instance and for a registry agent started from a local command, which has no other account.
    pub fn account_selector_of(&self, instance_id: &str) -> Option<AccountSelector> {
        let instance = self.instance(instance_id)?;
        if instance.driver == ACP_REGISTRY && instance.acp_agent_id.is_none() {
            return None;
        }
        Some(AccountSelector {
            driver: instance.driver,
            acp_agent_id: instance.acp_agent_id,
        })
    }

    /// The model an account starts with when none was asked for: its own default, else the first current one.
    pub fn default_model(&self, instance_id: &str) -> Option<String> {
        let state = self.state.lock().expect("providers");
        let models = &state.probes.get(instance_id)?.models;
        let current = |m: &&goat2_contracts::ServerProviderModel| m.is_legacy != Some(true);
        models
            .iter()
            .filter(current)
            .find(|m| m.is_default == Some(true))
            .or_else(|| models.iter().find(current))
            .or_else(|| models.first())
            .map(|m| m.slug.clone())
    }

    /// The account of new work that names none: the driver's default when it takes work, else the next open one
    /// in the person's order. An account not checked yet counts as open.
    pub fn select_omitted_account(
        &self,
        selector: &AccountSelector,
        model: Option<&str>,
    ) -> Result<String, AccountRefusal> {
        let cut_id = uuid::Uuid::new_v4().to_string();
        let decision = self.resolve_driver_account(selector, model, &cut_id);
        self.end_account_walk(&cut_id);
        if let Some(id) = decision.chosen_instance_id {
            if !decision.skipped.is_empty() {
                tracing::info!(
                    instance = %id,
                    skipped = decision.skipped.len(),
                    "new work starts on another account than the default"
                );
            }
            return Ok(id);
        }
        let retry_at =
            self.first_reopening(decision.skipped.iter().map(|(id, _)| id.as_str()), model);
        let mut message = format!("No {} account can take new work now.", selector.driver);
        for (id, reason) in &decision.skipped {
            message.push_str(&format!(" {id}: {}.", reason.as_str()));
        }
        if let Some(at) = &retry_at {
            message.push_str(&format!(" The first one opens again at {at}."));
        }
        let limited = decision.skipped.iter().any(|(_, reason)| is_limit(reason));
        if limited && !self.listing_settings().automatic_account_switching {
            message.push_str(
                " GOAT moves work to another account only while automaticAccountSwitching is on.",
            );
        }
        message.push_str(" Name an account with providerInstanceId, or see provider.list.");
        Err(AccountRefusal {
            reason: "no_open_account",
            message,
            retry_at,
        })
    }
}

#[cfg(test)]
#[path = "account_start_tests.rs"]
mod tests;
