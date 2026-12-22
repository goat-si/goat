//! The account of new work: a named one is checked, an omitted one is chosen.

use goat2_contracts::{AccountClosedReason, AccountSelector};
#[cfg(test)]
use goat2_engine_api::AccountSignal;

#[cfg(test)]
use super::account_health::classify;
use super::account_health::{AccountCandidate, choose, is_api_key};
use super::*;

/// Why new work cannot start on an account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountRefusal {
    pub reason: &'static str,
    pub message: String,
    /// When the first closed account opens again, if that is known.
    pub retry_at: Option<String>,
}

/// Whether an account's catalog has model. A list that is empty (not checked yet) or that names models in
/// another form than sessions do (Antigravity) says nothing, so the provider answers for itself.
fn offers(driver: &str, probe: Option<&ProviderProbeResult>, model: &str) -> bool {
    let Some(probe) = probe.filter(|p| !p.models.is_empty()) else {
        return true;
    };
    driver == crate::engine::acp::ANTIGRAVITY
        || probe.models.iter().any(|m| {
            m.slug == model
                || m.aliases
                    .as_ref()
                    .is_some_and(|names| names.iter().any(|n| n.eq_ignore_ascii_case(model)))
        })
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

    /// The account of new work that names none: the driver's default when it takes work, else the next open one
    /// in the person's order. An account not checked yet counts as open.
    pub fn select_omitted_account(
        &self,
        selector: &AccountSelector,
        model: Option<&str>,
    ) -> Result<String, AccountRefusal> {
        let settings = self.listing_settings();
        let chosen_default = settings.driver_default_accounts.get(&selector.driver);
        let default_id = chosen_default.unwrap_or(&selector.driver);
        let model = model.filter(|m| *m != "default");
        let mut candidates: Vec<(AccountCandidate, bool)> = {
            let state = self.state.lock().expect("providers");
            state
                .instances
                .iter()
                .filter(|i| {
                    i.enabled
                        && i.driver == selector.driver
                        && (i.driver != ACP_REGISTRY || i.acp_agent_id == selector.acp_agent_id)
                        && self.check_instance_allowed(i).is_ok()
                })
                .filter_map(|i| {
                    let probe = state.probes.get(&i.instance_id);
                    let broken = probe.is_some_and(|p| {
                        !p.installed
                            || matches!(
                                p.status,
                                ServerProviderState::Error | ServerProviderState::Disabled
                            )
                    });
                    if broken {
                        return None;
                    }
                    let auth = probe.map_or_else(refresh::unknown_auth, |p| p.auth.clone());
                    let candidate = AccountCandidate {
                        instance_id: i.instance_id.clone(),
                        health: self.health_in(&state, &settings, i, &auth, model),
                        api_key: is_api_key(&auth),
                    };
                    let offered = model.is_none_or(|m| offers(&i.driver, probe, m));
                    Some((candidate, offered))
                })
                .collect()
        };
        // When no account lists the model, the start reports that as it always has.
        if candidates.iter().any(|(_, offered)| *offered) {
            candidates.retain(|(_, offered)| *offered);
        }
        let mut candidates: Vec<_> = candidates.into_iter().map(|(c, _)| c).collect();
        // The built-in slot is a default nobody chose. When it bills per use and the person also has a signed-in
        // subscription, it is left out like every other key.
        let subscription = candidates
            .iter()
            .any(|c| !c.api_key && c.health.closed_reason != Some(AccountClosedReason::SignedOut));
        if settings.exclude_api_keys_from_auto_switch && chosen_default.is_none() && subscription {
            candidates.retain(|c| !c.api_key);
        }
        let order = settings
            .provider_account_order
            .get(&selector.driver)
            .map_or(&[][..], Vec::as_slice);
        let decision = choose(
            default_id,
            order,
            &candidates,
            settings.exclude_api_keys_from_auto_switch,
            |_| true,
        );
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
        let retry_at = candidates
            .iter()
            .filter_map(|c| c.health.cooldown_until.clone())
            .min();
        let mut message = format!("No {} account can take new work now.", selector.driver);
        for (id, reason) in &decision.skipped {
            message.push_str(&format!(" {id}: {}.", reason.as_str()));
        }
        if let Some(at) = &retry_at {
            message.push_str(&format!(" The first one opens again at {at}."));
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
