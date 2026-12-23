//! The live side of [super::account_health]: recording what engines report about their accounts, keeping it
//! across a restart, finding a second entry of one account, moving a driver's default after a sign-out, and
//! choosing the account of a session that names none.

use goat2_contracts::{
    HostSettings, ProviderAccountHealth, ServerProviderAuth, ServerProviderAuthStatus,
};
use goat2_engine_api::AccountSignal;

use super::account_health::{
    AccountCandidate, AccountFacts, AccountSelectionDecision, CooldownBook, HealthFile, SignIn,
    choose, classify, evaluate, is_api_key, same_account, takes_work, worth_showing,
};
use super::*;

/// Under the data dir, readable by this user only: instance ids, reasons and times.
const HEALTH_FILE: &str = "account-health.json";

fn now_ms() -> i64 {
    goat2_engine_api::now_ms()
}

pub(super) fn load(data_dir: &Path) -> CooldownBook {
    let path = data_dir.join(HEALTH_FILE);
    let set_aside = |why: &dyn std::fmt::Display| {
        let aside = path.with_extension(format!(
            "json.unreadable-{}",
            crate::util::now_rfc3339().replace(':', "-")
        ));
        tracing::warn!(%why, "account health unreadable; kept aside, starting without cooldowns");
        if let Err(error) = std::fs::rename(&path, &aside) {
            tracing::warn!(%error, "the unreadable account health file could not be kept aside");
        }
    };
    match std::fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice::<HealthFile>(&bytes) {
            Ok(file) => return CooldownBook::from_file(file, now_ms()),
            Err(error) => set_aside(&error),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => set_aside(&error),
    }
    CooldownBook::default()
}

/// A check found who the instance is signed in as, before its row is replaced. An account that was signed out
/// at the last check starts over, and cooldowns of another account than this one end.
pub(super) fn note_sign_in(
    state: &mut State,
    instance: &ProviderInstance,
    auth: &ServerProviderAuth,
) {
    if auth.status != ServerProviderAuthStatus::Authenticated {
        return;
    }
    let id = instance.instance_id.as_str();
    if state
        .probes
        .get(id)
        .is_some_and(|last| last.auth.status == ServerProviderAuthStatus::Unauthenticated)
    {
        state.health.signed_in_again(id);
    }
    let email = auth.email.as_deref();
    if let Some(account) = goat2_contracts::usage_account_identity(&instance.driver, email, None) {
        state.health.note_account(id, &account.key);
    }
}

/// Whether two instances run the same provider: registry agents share a driver but each is its own.
fn same_provider(a: &ProviderInstance, b: &ProviderInstance) -> bool {
    a.driver == b.driver
        && (a.driver != ACP_REGISTRY
            || (a.acp_agent_id.is_some() && a.acp_agent_id == b.acp_agent_id))
}

/// The first other instance of the same provider signed in to the account of own.
fn sibling_with<'a>(
    state: &'a State,
    instance: &ProviderInstance,
    own: SignIn<'_>,
    among: impl Iterator<Item = &'a ProviderInstance>,
) -> Option<&'a str> {
    among
        .filter(|other| other.instance_id != instance.instance_id && same_provider(instance, other))
        .find(|other| {
            state.probes.get(&other.instance_id).is_some_and(|probe| {
                let other = SignIn {
                    auth: &probe.auth,
                    account_id: usage::reported_account_id(state, &other.instance_id),
                };
                same_account(&instance.driver, own, other)
            })
        })
        .map(|other| other.instance_id.as_str())
}

impl Providers {
    fn account_settings(&self) -> HostSettings {
        self.settings
            .get()
            .map_or_else(HostSettings::default, |store| store.get())
    }

    /// The health of an instance as the providers list shows it, for a session of model when one is named.
    pub(super) fn health_in(
        &self,
        state: &State,
        settings: &HostSettings,
        instance: &ProviderInstance,
        auth: &ServerProviderAuth,
        model: Option<&str>,
    ) -> ProviderAccountHealth {
        let id = instance.instance_id.as_str();
        // The earlier entry keeps the account; each later one points at it.
        let earlier = state.instances.iter().take_while(|i| i.instance_id != id);
        let usage = usage::latest_usage_in(state, id);
        let own = SignIn {
            auth,
            account_id: usage::reported_account_id(state, id),
        };
        evaluate(
            &state.health,
            &AccountFacts {
                driver: &instance.driver,
                instance_id: id,
                paused: settings
                    .paused_accounts
                    .get(&instance.driver)
                    .is_some_and(|ids| ids.iter().any(|i| i == id)),
                signed_out: auth.status == ServerProviderAuthStatus::Unauthenticated,
                usage: usage.as_ref(),
                allow_extra_credits: settings.codex_allow_extra_credits,
                duplicate_of: sibling_with(state, instance, own, earlier),
                model,
                now_ms: now_ms(),
            },
        )
    }

    /// [Self::health_in] for the providers list: absent while there is nothing to say.
    pub(super) fn listed_health(
        &self,
        state: &State,
        settings: &HostSettings,
        instance: &ProviderInstance,
        auth: &ServerProviderAuth,
    ) -> Option<ProviderAccountHealth> {
        if !instance.enabled {
            return None;
        }
        Some(self.health_in(state, settings, instance, auth, None)).filter(worth_showing)
    }

    pub(super) fn listing_settings(&self) -> HostSettings {
        self.account_settings()
    }

    /// Writes the cooldowns when they changed since the last write. Never called with the state held: the
    /// disk must not stop probes and publishing.
    pub(super) fn save_account_health(&self) {
        let mut saved = self
            .health_saved
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (revision, file) = {
            let state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if state.health.revision() == *saved {
                return;
            }
            (state.health.revision(), state.health.to_file())
        };
        match settings::save_private(&self.data_dir.join(HEALTH_FILE), &file) {
            Ok(()) => *saved = revision,
            Err(error) => {
                tracing::warn!(%error, "account health not saved; the next change tries again");
            }
        }
    }

    /// A session's engine reported a condition of its account. Dropped when the instance's sign-in changed
    /// since the session started: it speaks for the account before.
    pub fn record_account_signal(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
        session_epoch: u64,
        model: Option<&str>,
        signal: &AccountSignal,
    ) {
        let changed = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if state.usage_epochs.get(instance_id).copied().unwrap_or(0) != session_epoch {
                tracing::debug!("an account signal from a session older than the sign-in dropped");
                return;
            }
            let Some(driver) = driver_of(&state, instance_id) else {
                return;
            };
            let now = now_ms();
            let Some(verdict) = classify(&driver, model, signal, now) else {
                return;
            };
            tracing::info!(
                instance = instance_id,
                reason = verdict.reason.as_str(),
                bucket = %verdict.bucket,
                "a provider account stopped taking work"
            );
            state.health.record(&driver, instance_id, verdict, now)
        };
        if changed {
            self.publish(host);
        }
    }

    /// A turn on model that started at started_ms completed in a session of this instance.
    pub fn record_account_worked(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
        session_epoch: u64,
        model: Option<&str>,
        started_ms: i64,
    ) {
        let changed = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.usage_epochs.get(instance_id).copied().unwrap_or(0) == session_epoch
                && state.health.worked(instance_id, model, started_ms)
        };
        if changed {
            self.publish(host);
        }
    }

    /// Another instance of driver that is signed in to the account auth names, so a sign-in on instance_id
    /// that ends there can be refused as a second entry of one account. account_id is the provider's id of the
    /// account just signed in to. A Codex sign-in without one matches nothing.
    pub fn find_duplicate_sibling(
        &self,
        driver: &str,
        instance_id: &str,
        auth: &ServerProviderAuth,
        account_id: Option<&str>,
    ) -> Option<String> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let own = state
            .instances
            .iter()
            .find(|i| i.instance_id == instance_id && i.driver == driver)?;
        let new = SignIn { auth, account_id };
        sibling_with(&state, own, new, state.instances.iter()).map(str::to_owned)
    }

    /// The accounts of the provider sample runs that a session may use: on, and allowed on this host.
    fn account_candidates(
        &self,
        settings: &HostSettings,
        sample: &ProviderInstance,
        model: Option<&str>,
    ) -> Vec<AccountCandidate> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state
            .instances
            .iter()
            .filter(|i| {
                i.enabled && same_provider(sample, i) && self.check_instance_allowed(i).is_ok()
            })
            .filter_map(|i| {
                let probe = state.probes.get(&i.instance_id)?;
                Some(AccountCandidate {
                    instance_id: i.instance_id.clone(),
                    health: self.health_in(&state, settings, i, &probe.auth, model),
                    api_key: is_api_key(&probe.auth),
                    offers_model: model.is_none_or(|model| {
                        probe.installed
                            && (probe.models.is_empty()
                                || probe.models.iter().any(|m| m.slug == model))
                    }),
                })
            })
            .collect()
    }

    /// The account a session of driver gets when it names none: the person's default when it takes work,
    /// else the next open one in their order. Accounts already visited by the search cut_id are not
    /// offered again.
    pub fn resolve_driver_account(
        &self,
        driver: &str,
        model: Option<&str>,
        cut_id: &str,
    ) -> AccountSelectionDecision {
        let settings = self.account_settings();
        let default_id = settings
            .driver_default_accounts
            .get(driver)
            .cloned()
            .unwrap_or_else(|| driver.to_owned());
        self.resolve_from(&settings, driver, &default_id, model, cut_id)
    }

    fn resolve_from(
        &self,
        settings: &HostSettings,
        driver: &str,
        default_id: &str,
        model: Option<&str>,
        cut_id: &str,
    ) -> AccountSelectionDecision {
        let sample = self
            .instance(default_id)
            .filter(|i| i.driver == driver)
            .unwrap_or_else(|| ProviderInstance::default_slot(driver));
        let candidates = self.account_candidates(settings, &sample, model);
        let order = settings
            .provider_account_order
            .get(driver)
            .map_or(&[][..], Vec::as_slice);
        let mut cuts = self
            .walk_cuts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        choose(
            default_id,
            order,
            &candidates,
            settings.exclude_api_keys_from_auto_switch,
            |id| cuts.visit(cut_id, id),
        )
    }

    /// The search cut_id is over.
    pub fn end_account_walk(&self, cut_id: &str) {
        self.walk_cuts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .end(cut_id);
    }

    /// Where new work that inherits own's account goes when that account cannot take it: None keeps own.
    /// Not when the person turned automatic switching off, and only to an account that offers model.
    pub fn move_off_closed_account(
        &self,
        own: &str,
        model: &str,
    ) -> Option<AccountSelectionDecision> {
        let settings = self.account_settings();
        if !settings.automatic_account_switching {
            return None;
        }
        let instance = self.instance(own)?;
        let closed = {
            let state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let probe = state.probes.get(own)?;
            !takes_work(&self.health_in(&state, &settings, &instance, &probe.auth, Some(model)))
        };
        if !closed {
            return None;
        }
        let cut_id = uuid::Uuid::new_v4().to_string();
        let decision = if instance.driver == ACP_REGISTRY {
            self.resolve_from(&settings, &instance.driver, own, Some(model), &cut_id)
        } else {
            self.resolve_driver_account(&instance.driver, Some(model), &cut_id)
        };
        self.end_account_walk(&cut_id);
        decision
            .chosen_instance_id
            .as_deref()
            .is_some_and(|id| id != own)
            .then_some(decision)
    }

    /// After logged_out_id signed out: when it was driver's default, the next open signed-in account takes
    /// its place, or the choice is cleared when there is none. Returns the new default.
    pub fn promote_next_open_default_after_logout(
        &self,
        driver: &str,
        logged_out_id: &str,
    ) -> Option<String> {
        let store = self.settings.get()?;
        let settings = store.get();
        let was_default = settings
            .driver_default_accounts
            .get(driver)
            .map_or(driver, String::as_str)
            == logged_out_id;
        if !was_default {
            return None;
        }
        let sample = self.instance(logged_out_id)?;
        let signed_in: std::collections::HashSet<String> = {
            let state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state
                .probes
                .iter()
                .filter(|(_, p)| p.auth.status == ServerProviderAuthStatus::Authenticated)
                .map(|(id, _)| id.clone())
                .collect()
        };
        let candidates: Vec<_> = self
            .account_candidates(&settings, &sample, None)
            .into_iter()
            .filter(|c| c.instance_id != logged_out_id && signed_in.contains(&c.instance_id))
            .collect();
        let order = settings
            .provider_account_order
            .get(driver)
            .map_or(&[][..], Vec::as_slice);
        let next = choose(
            logged_out_id,
            order,
            &candidates,
            settings.exclude_api_keys_from_auto_switch,
            |_| true,
        )
        .chosen_instance_id;
        let mut applied = false;
        let written = store.update(|s| {
            // A choice the person made meanwhile stands.
            let current = s
                .driver_default_accounts
                .get(driver)
                .map_or(driver, String::as_str);
            if current != logged_out_id {
                return;
            }
            match &next {
                Some(id) => {
                    s.driver_default_accounts
                        .insert(driver.to_owned(), id.clone());
                }
                None => {
                    s.driver_default_accounts.remove(driver);
                }
            }
            applied = true;
        });
        if let Err(why) = written {
            tracing::warn!(%why, "the default account was not moved after a sign-out");
            return None;
        }
        next.filter(|_| applied)
    }
}

pub(super) fn driver_of(state: &State, instance_id: &str) -> Option<String> {
    state
        .instances
        .iter()
        .find(|i| i.instance_id == instance_id)
        .map(|i| i.driver.clone())
}

#[cfg(test)]
#[path = "account_select_tests.rs"]
mod tests;
