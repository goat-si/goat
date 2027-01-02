//! The account of new work: a named one is checked, an omitted one is chosen.

use goat2_contracts::{AccountClosedReason, AccountSelector, HostSettings, ProviderAccountHealth};
#[cfg(test)]
use goat2_engine_api::AccountSignal;

#[cfg(test)]
use super::account_health::classify;
use super::account_health::{AccountSelectionDecision, is_limit};
use super::*;

/// Why new work cannot start on an account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountRefusal {
    pub reason: &'static str,
    pub message: String,
    /// When the first closed account opens again, if that is known.
    pub retry_at: Option<String>,
    /// The same start can go through later without anyone doing anything.
    pub retryable: bool,
}

/// Refuses a named account a person paused, as the settings say it.
pub(super) fn refuse_paused(
    settings: &HostSettings,
    instance: &ProviderInstance,
) -> Result<(), AccountRefusal> {
    let instance_id = &instance.instance_id;
    let paused = settings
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
        retryable: false,
    })
}

impl Providers {
    /// Whether new work may name this account. A pause refuses it, and so does a sign-in the provider closed for
    /// good. A limit does not, since it may have ended meanwhile, nor an unpaid bill, which needs no new sign-in, and
    /// a person who names a paid key means it. The pause is read from the settings, because the health of a paused
    /// account can show another reason first.
    pub fn check_named_account(&self, instance_id: &str) -> Result<(), AccountRefusal> {
        let Some(instance) = self.instance(instance_id) else {
            return Ok(());
        };
        let settings = self.listing_settings();
        refuse_paused(&settings, &instance)?;
        let health = {
            let state = self.locked();
            let auth =
                (state.probes.get(instance_id)).map_or_else(unknown_auth, |row| row.auth.clone());
            self.health_in(&state, &settings, &instance, &auth, None)
        };
        Self::refuse_closed(instance_id, health)
    }

    /// Refuses a named account that its provider closed for good.
    pub(super) fn refuse_closed(
        instance_id: &str,
        health: ProviderAccountHealth,
    ) -> Result<(), AccountRefusal> {
        if !matches!(
            health.closed_reason,
            Some(
                AccountClosedReason::NeedsReauth
                    | AccountClosedReason::AccountDeactivated
                    | AccountClosedReason::OrgDisabled
            )
        ) {
            return Ok(());
        }
        let why = health.diagnostic_reason.unwrap_or_default();
        let appeal = health
            .appeal_url
            .map(|url| format!(" The provider names {url} for this."))
            .unwrap_or_default();
        Err(AccountRefusal {
            reason: "account_closed",
            message: format!(
                "Account {instance_id} cannot take new work. {why}{appeal} Use provider.login to sign it in again, or name another account."
            ),
            retry_at: None,
            retryable: false,
        })
    }

    /// Whether a run may start on this account now: not while its last check found it signed out.
    pub fn check_signed_in(&self, instance_id: &str) -> Result<(), AccountRefusal> {
        let state = self.locked();
        let signed_out = state
            .probes
            .get(instance_id)
            .is_some_and(|row| row.auth.status == ServerProviderAuthStatus::Unauthenticated);
        if !signed_out {
            return Ok(());
        }
        Err(AccountRefusal {
            reason: "provider_unavailable",
            message: format!(
                "Account {instance_id} is signed out, so nothing can run on it. Use provider.login to sign it in, or name another account."
            ),
            retry_at: None,
            retryable: false,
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
        let state = self.locked();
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
        self.selected_account(
            &selector.driver,
            selector.acp_agent_id.as_deref(),
            model,
            decision,
        )
    }

    /// [Self::select_omitted_account] for the instances of driver that among names
    /// ([Self::resolve_account_among]).
    pub(super) fn select_among(
        &self,
        driver: &str,
        model: Option<&str>,
        among: &dyn Fn(&ProviderInstance) -> bool,
    ) -> Result<String, AccountRefusal> {
        let cut_id = uuid::Uuid::new_v4().to_string();
        let decision = self.resolve_account_among(driver, model, &cut_id, among);
        self.end_account_walk(&cut_id);
        let acp_agent_id = if driver == ACP_REGISTRY {
            let state = self.locked();
            state
                .instances
                .iter()
                .find(|i| among(i))
                .and_then(|i| i.acp_agent_id.clone())
        } else {
            None
        };
        self.selected_account(driver, acp_agent_id.as_deref(), model, decision)
    }

    pub(super) fn selected_account(
        &self,
        driver: &str,
        acp_agent_id: Option<&str>,
        model: Option<&str>,
        decision: AccountSelectionDecision,
    ) -> Result<String, AccountRefusal> {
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
        let mut message = format!("No {driver} account can take new work now.");
        for (id, reason) in &decision.skipped {
            message.push_str(&format!(" {id}: {}.", reason.as_str()));
        }
        for id in &decision.being_checked {
            message.push_str(&format!(
                " {id} is being checked, because its sign-in may have changed. Try again in a moment."
            ));
        }
        if let Some(at) = &retry_at {
            message.push_str(&format!(" The first one opens again at {at}."));
        }
        let limited = decision.skipped.iter().any(|(_, reason)| is_limit(reason));
        let settings = self.listing_settings();
        let switching_allowed =
            self.effective_switching_for_driver(&settings, driver, acp_agent_id, None);
        if (limited || !decision.being_checked.is_empty()) && !switching_allowed {
            message.push_str(
                " GOAT moves work to another account only while automaticAccountSwitching and the provider's autoSwitchAccount toggle are on.",
            );
        }
        message.push_str(" Name an account with providerInstanceId, or see provider.list.");
        Err(AccountRefusal {
            reason: "no_open_account",
            message,
            retryable: retry_at.is_some() || !decision.being_checked.is_empty(),
            retry_at,
        })
    }
}

#[cfg(test)]
#[path = "account_start_tests.rs"]
mod tests;
