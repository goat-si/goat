//! The live side of [super::account_health]: recording what engines report about their accounts, keeping it
//! across a restart, finding a second entry of one account, moving a driver's default after a sign-out, and
//! choosing the account of a session that names none.

use goat2_contracts::{
    AccountClosedReason, AccountHealthStatus, AccountSelector, HostSettings, ProviderAccountHealth,
    ServerProviderAuth, ServerProviderAuthStatus,
};
use goat2_engine_api::{AccountSignal, now_ms};

use super::account_health::{
    AccountCandidate, AccountFacts, AccountKind, AccountSelectionDecision, CooldownBook,
    HealthFile, choose, classify, evaluate, is_api_key, is_limit, takes_work, worth_showing,
};
use super::account_identity::{
    AccountExpectation, AccountMatchOutcome, SignIn, UnconfirmedReason, match_account, same_account,
};
use super::capability_manifest::account_signed_out;
use super::*;

/// Under the data dir, readable by this user only: instance ids, reasons and times.
const HEALTH_FILE: &str = "account-health.json";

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

/// Clears all blocked and expired cooldowns for `instance_id` immediately on a fresh login,
/// advancing its usage epoch so stale in-flight signals from older sessions are dropped.
pub(super) fn clear_cooldowns_in(state: &mut State, instance_id: &str) -> bool {
    *state
        .usage_epochs
        .entry(instance_id.to_owned())
        .or_default() += 1;
    state.health.clear_cooldowns_on_login(instance_id)
}

/// A check found who the instance is signed in as, before its row is replaced. An account that was signed out
/// at the last check starts over, and cooldowns of another account than this one end.
pub(super) fn note_sign_in(
    state: &mut State,
    instance: &ProviderInstance,
    auth: &ServerProviderAuth,
) {
    let id = instance.instance_id.as_str();
    sign_in_check::forget_if_contradicted(state, id, auth);
    sign_in_check::note_check(state, id, auth);
    if auth.status != ServerProviderAuthStatus::Authenticated {
        return;
    }
    state.health.set_kind(id, Some(kind_now(auth)));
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

fn kind_now(auth: &ServerProviderAuth) -> AccountKind {
    AccountKind {
        api_key: is_api_key(auth),
        current: true,
    }
}

/// How an instance signs in: as its row says, else as its last finished check did. None when it never had one.
fn kind_of(state: &State, instance_id: &str) -> Option<AccountKind> {
    let signed_in = state
        .probes
        .get(instance_id)
        .filter(|row| row.auth.status == ServerProviderAuthStatus::Authenticated);
    signed_in
        .map(|row| kind_now(&row.auth))
        .or_else(|| state.health.kind(instance_id))
}

/// The instance's row is about to be replaced by one that names no sign-in.
pub(super) fn keep_kind(state: &mut State, instance_id: &str) {
    if state.health.kind(instance_id).is_none() {
        let kind = kind_of(state, instance_id);
        state.health.set_kind(instance_id, kind);
    }
}

/// The instance signed in anew, or its settings may have changed its sign-in: the next check says how it signs in.
pub(super) fn kind_may_change(state: &mut State, instance_id: &str) {
    keep_kind(state, instance_id);
    let kind = state.health.kind(instance_id).map(|kind| AccountKind {
        current: false,
        ..kind
    });
    state.health.set_kind(instance_id, kind);
}

/// Whether two instances run the same provider: registry agents share a driver but each is its own.
pub(super) fn same_provider(a: &ProviderInstance, b: &ProviderInstance) -> bool {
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

/// Whether instance is signed in to the expected account, as far as the host knows for certain.
pub(super) fn match_instance(
    state: &State,
    instance: &ProviderInstance,
    expected: &AccountExpectation,
) -> AccountMatchOutcome {
    match sign_in_check::confirmed_sign_in(state, &instance.instance_id) {
        Ok(sign_in) => match_sign_in(state, instance, expected, sign_in),
        Err(reason) => AccountMatchOutcome::IdentityUnconfirmed {
            instance_id: instance.instance_id.clone(),
            reason,
        },
    }
}

/// [match_account] for an instance among the others of its provider. An address alone does not say which of its
/// workspaces is meant, so it is not enough while another instance has the same address, or had it when it was last
/// read, and is not known to be the same account.
pub(super) fn match_sign_in(
    state: &State,
    instance: &ProviderInstance,
    expected: &AccountExpectation,
    sign_in: SignIn<'_>,
) -> AccountMatchOutcome {
    let id = instance.instance_id.as_str();
    let outcome = match_account(&instance.driver, id, expected, sign_in);
    let matched =
        |outcome: &AccountMatchOutcome| matches!(outcome, AccountMatchOutcome::Matched { .. });
    if !matched(&outcome) || expected.names_account_id() {
        return outcome;
    }
    let several = state
        .instances
        .iter()
        .filter(|other| other.instance_id != id && same_provider(instance, other))
        .filter_map(|other| {
            let id = other.instance_id.as_str();
            let known = sign_in_check::confirmed_sign_in(state, id).ok();
            known.or_else(|| sign_in_check::last_sign_in(state, id))
        })
        .any(|other| {
            matched(&match_account(&instance.driver, id, expected, other))
                && !same_account(&instance.driver, sign_in, other)
        });
    if several {
        return AccountMatchOutcome::IdentityUnconfirmed {
            instance_id: id.to_owned(),
            reason: UnconfirmedReason::SeveralWorkspaces,
        };
    }
    outcome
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

/// Whether instance runs the provider selector names.
fn is_of(selector: &AccountSelector, instance: &ProviderInstance) -> bool {
    instance.driver == selector.driver
        && (instance.driver != ACP_REGISTRY
            || (instance.acp_agent_id.is_some() && instance.acp_agent_id == selector.acp_agent_id))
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

    /// Immediately clears all blocked, active, and expired cooldowns for `instance_id` after the
    /// user completes a fresh login, fencing stale session signals and persisting the updated
    /// health state. Returns whether any cooldown entry was cleared.
    pub fn clear_account_cooldowns_after_login(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
    ) -> bool {
        let cleared = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            clear_cooldowns_in(&mut state, instance_id)
        };
        self.publish(host);
        cleared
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

    /// The entry of selector's provider that is signed in to the expected account, one that is on before one that is
    /// off. That nobody has the account is said only when every entry is confirmed as another one.
    pub fn find_expected_account(
        &self,
        selector: &AccountSelector,
        expected: &AccountExpectation,
    ) -> AccountMatchOutcome {
        let state = self.locked();
        let (on, off): (Vec<_>, Vec<_>) = state
            .instances
            .iter()
            .filter(|i| is_of(selector, i))
            .partition(|i| i.enabled);
        let mut unconfirmed = None;
        for instance in on.into_iter().chain(off) {
            match match_instance(&state, instance, expected) {
                AccountMatchOutcome::Mismatch { .. } => {}
                several @ AccountMatchOutcome::IdentityUnconfirmed {
                    reason: UnconfirmedReason::SeveralWorkspaces,
                    ..
                } => return several,
                other @ AccountMatchOutcome::IdentityUnconfirmed { .. } => {
                    unconfirmed.get_or_insert(other);
                }
                found => return found,
            }
        }
        unconfirmed.unwrap_or(AccountMatchOutcome::Mismatch { instance_id: None })
    }

    /// The accounts of selector's provider that a session may use: on, allowed on this host, installed and not
    /// failing. One not checked yet counts as open. One that a limit closes is listed also when its check failed,
    /// so the search still ends at it ([choose]).
    pub(super) fn account_candidates(
        &self,
        settings: &HostSettings,
        among: &dyn Fn(&ProviderInstance) -> bool,
        model: Option<&str>,
    ) -> Vec<AccountCandidate> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut candidates: Vec<AccountCandidate> = state
            .instances
            .iter()
            .filter(|i| i.enabled && among(i) && self.check_instance_allowed(i).is_ok())
            .filter_map(|i| {
                let probe = state.probes.get(&i.instance_id);
                let broken = probe.is_some_and(|p| {
                    !p.installed
                        || matches!(
                            p.status,
                            ServerProviderState::Error | ServerProviderState::Disabled
                        )
                });
                let auth = probe.map_or_else(unknown_auth, |p| p.auth.clone());
                let health = self.health_in(&state, settings, i, &auth, model);
                if broken && !health.closed_reason.as_ref().is_some_and(is_limit) {
                    return None;
                }
                Some(AccountCandidate {
                    instance_id: i.instance_id.clone(),
                    health,
                    api_key: is_api_key(&auth)
                        || kind_of(&state, &i.instance_id).is_some_and(|kind| kind.api_key),
                    being_checked: false,
                    offers_model: model.is_none_or(|m| offers(&i.driver, probe, m)),
                })
            })
            .collect();
        // A signed-out Aside account runs only some models, so it gives its place to one that is ready.
        let row = |c: &AccountCandidate| state.probes.get(&c.instance_id);
        if candidates.iter().any(|c| {
            let ready = row(c).is_some_and(|p| p.status == ServerProviderState::Ready);
            ready && c.offers_model && takes_work(&c.health)
        }) {
            for c in &mut candidates {
                if takes_work(&c.health) && row(c).is_some_and(account_signed_out) {
                    c.health.status = AccountHealthStatus::Closed;
                    c.health.closed_reason = Some(AccountClosedReason::SignedOut);
                }
            }
        }
        candidates
    }

    /// While the person has a subscription of selector's provider, new work costs nothing extra: the built-in slot, a
    /// default nobody chose, is left out like every other key, and an account that may bill per use has to wait for its
    /// check. A default the person chose is theirs to use either way.
    pub(super) fn leave_out_paid(
        &self,
        among: &dyn Fn(&ProviderInstance) -> bool,
        candidates: &mut Vec<AccountCandidate>,
        chosen_default: Option<&str>,
    ) {
        let state = self.locked();
        let signed_out = |id: &str| {
            state
                .probes
                .get(id)
                .is_some_and(|row| row.auth.status == ServerProviderAuthStatus::Unauthenticated)
        };
        let subscriptions: Vec<&str> = state
            .instances
            .iter()
            .filter(|i| i.enabled && among(i) && self.check_instance_allowed(i).is_ok())
            .map(|i| i.instance_id.as_str())
            .filter(|id| kind_of(&state, id).is_some_and(|kind| !kind.api_key) && !signed_out(id))
            .collect();
        if subscriptions.is_empty() {
            return;
        }
        candidates.retain(|c| chosen_default.is_some() || !c.api_key);
        for c in candidates {
            let id = c.instance_id.as_str();
            c.being_checked = !c.api_key
                && chosen_default != Some(id)
                && !kind_of(&state, id).is_some_and(|kind| kind.current)
                && subscriptions.iter().any(|other| *other != id);
        }
    }

    fn signed_in_accounts(&self) -> std::collections::HashSet<String> {
        let state = self.locked();
        state
            .probes
            .iter()
            .filter(|(_, p)| p.auth.status == ServerProviderAuthStatus::Authenticated)
            .map(|(id, _)| id.clone())
            // Its row can be of the account before.
            .filter(|id| !sign_in_check::is_signing_in(&state, id))
            .collect()
    }

    /// The account a session of a provider gets when it names none: the person's default when it takes work,
    /// else the next open one in their order. Accounts already visited by the search cut_id are not
    /// offered again.
    pub fn resolve_driver_account(
        &self,
        selector: &AccountSelector,
        model: Option<&str>,
        cut_id: &str,
    ) -> AccountSelectionDecision {
        let among = |i: &ProviderInstance| is_of(selector, i);
        self.resolve_account_among(&selector.driver, model, cut_id, &among)
    }

    /// [Self::resolve_driver_account] for the instances of driver that among names.
    pub(super) fn resolve_account_among(
        &self,
        driver: &str,
        model: Option<&str>,
        cut_id: &str,
        among: &dyn Fn(&ProviderInstance) -> bool,
    ) -> AccountSelectionDecision {
        let settings = self.account_settings();
        let model = model.filter(|m| *m != "default");
        let chosen_default = settings.driver_default_accounts.get(driver);
        let exclude_api_keys = settings.exclude_api_keys_from_auto_switch;
        let mut candidates = self.account_candidates(&settings, among, model);
        // When no account lists the model, the start reports that as it always has.
        if !candidates.iter().any(|c| c.offers_model) {
            for candidate in &mut candidates {
                candidate.offers_model = true;
            }
        }
        if exclude_api_keys {
            let chosen = chosen_default.map(String::as_str);
            self.leave_out_paid(among, &mut candidates, chosen);
        }
        let order = settings
            .provider_account_order
            .get(driver)
            .map_or(&[][..], Vec::as_slice);
        let mut cuts = self
            .walk_cuts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        choose(
            chosen_default.map_or(driver, String::as_str),
            order,
            &candidates,
            exclude_api_keys,
            settings.automatic_account_switching,
            |id| cuts.visit(cut_id, id),
        )
    }

    /// When the first of these closed accounts opens again, if that is known.
    pub(super) fn first_reopening<'a>(
        &self,
        closed: impl Iterator<Item = &'a str>,
        model: Option<&str>,
    ) -> Option<String> {
        let settings = self.account_settings();
        let state = self.locked();
        closed
            .filter_map(|id| {
                let instance = state.instances.iter().find(|i| i.instance_id == id)?;
                let auth = (state.probes.get(id)).map_or_else(unknown_auth, |row| row.auth.clone());
                self.health_in(&state, &settings, instance, &auth, model)
                    .cooldown_until
            })
            .min()
    }

    /// The search cut_id is over.
    pub fn end_account_walk(&self, cut_id: &str) {
        self.walk_cuts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .end(cut_id);
    }

    /// A removed account leaves its driver's default, order and pauses, so a later one with its id starts clean.
    pub(super) fn forget_account_settings(&self, driver: &str, removed_id: &str) {
        let Some(store) = self.settings.get() else {
            return;
        };
        let settings = store.get();
        let lists = [&settings.provider_account_order, &settings.paused_accounts];
        let named = settings
            .driver_default_accounts
            .get(driver)
            .map(String::as_str)
            == Some(removed_id)
            || lists
                .iter()
                .filter_map(|list| list.get(driver))
                .any(|ids| ids.iter().any(|id| id == removed_id));
        if !named {
            return;
        }
        let written = store.update(|s| {
            if s.driver_default_accounts.get(driver).map(String::as_str) == Some(removed_id) {
                s.driver_default_accounts.remove(driver);
            }
            for list in [&mut s.provider_account_order, &mut s.paused_accounts] {
                if let Some(ids) = list.get_mut(driver) {
                    ids.retain(|id| id != removed_id);
                    if ids.is_empty() {
                        list.remove(driver);
                    }
                }
            }
        });
        if let Err(why) = written {
            tracing::warn!(%why, "the settings of a removed account were not cleared");
        }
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
        let own = self.instance(logged_out_id)?;
        let selector = self.account_selector_of(logged_out_id)?;
        let signed_in = self.signed_in_accounts();
        let candidates: Vec<_> = self
            .account_candidates(&settings, &|i| is_of(&selector, i), None)
            .into_iter()
            .filter(|c| c.instance_id != logged_out_id && signed_in.contains(&c.instance_id))
            // Its row still says signed in, but the sign-out took its sign-in too.
            .filter(|c| {
                self.instance(&c.instance_id)
                    .is_none_or(|other| !self.shares_credentials(&own, &other))
            })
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
            true,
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
