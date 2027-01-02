//! Threads that follow a driver's default account, and where a thread stopped at a limit can go on
//! (goat-si/goat#7245). This decides; goat2-host-control-runtime moves the threads.

use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

use goat2_contracts::{
    HostSettings, InputId, RequestKind, RequestOpened, RunId, RunOutcome,
    RunningSessionSwitchPolicy, ServerProviderAuthStatus, ThreadCard, ThreadId, ThreadStatus,
    account_move,
};

use goat2_host_store::ThreadStore;

use super::account_health::{choose, takes_work};
use super::account_select::same_provider;
use super::*;

/// How often a waiter looks whether a failover is decided.
const DECIDED_CHECK: Duration = Duration::from_millis(20);
/// How often it looks while the turn that reached the limit still runs: its provider may retry for minutes.
const RUNNING_CHECK: Duration = Duration::from_millis(500);
/// The runner decides within one try. A mark this old is a leftover, and nobody waits for it.
const DECIDED_WITHIN: Duration = Duration::from_secs(120);

/// Threads to move to one account, handed to the runner that moves them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountMove {
    pub driver: String,
    pub to: String,
    pub threads: Vec<ThreadId>,
    /// They follow the driver's default, so they stay when it changed again before their turn.
    pub follows_default: bool,
}

/// Where a thread stopped at a limit can go on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Failover {
    pub account: Option<String>,
    /// Accounts nobody checked since the host started. One of them may be able to take over.
    pub unchecked: Vec<String>,
}

/// The account of driver that new work uses when it names none.
pub fn default_account<'a>(settings: &'a HostSettings, driver: &'a str) -> &'a str {
    settings
        .driver_default_accounts
        .get(driver)
        .map_or(driver, String::as_str)
}

/// Whether the thread is stopped at a usage limit, with no turn running.
pub fn stopped_at_limit(card: &ThreadCard) -> bool {
    card.active_run_id.is_none()
        && card
            .needs_you
            .as_ref()
            .is_some_and(|needs| needs.kind == RequestKind::UsageLimit)
}

/// Whether a thread has work that a change of its account reaches: a turn running or waiting to start, or one that
/// a usage limit stopped. An idle, settled or archived thread has none.
pub fn has_work(card: &ThreadCard) -> bool {
    card.archived_at.is_none()
        && (card.active_run_id.is_some()
            || card.status == ThreadStatus::Queued
            || (stopped_at_limit(card) && card.settled_at.is_none()))
}

/// Whether automatic failover may take the thread: stopped at a limit, with work to go on with.
pub fn waits_at_limit(card: &ThreadCard) -> bool {
    stopped_at_limit(card) && has_work(card)
}

impl Providers {
    /// The runner that moves threads. Without one no thread moves and no edit counts any.
    pub fn set_account_moves(&self, moves: tokio::sync::mpsc::UnboundedSender<AccountMove>) {
        if self.account_moves.set(moves).is_err() {
            tracing::warn!("account moves already have a runner");
        }
    }

    pub(super) fn moves_threads(&self) -> bool {
        self.account_moves.get().is_some_and(|tx| !tx.is_closed())
    }

    pub(super) fn send_move(&self, account_move: AccountMove) {
        if let Some(tx) = self.account_moves.get()
            && tx.send(account_move).is_err()
        {
            tracing::warn!("threads were not moved: the host is stopping");
        }
    }

    fn failing_over(&self) -> std::sync::MutexGuard<'_, HashMap<ThreadId, Instant>> {
        self.failing_over
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether a thread at its limit would go on by itself: the person lets it and another account is ready.
    fn can_fail_over(&self, card: &ThreadCard) -> bool {
        let policy = self
            .listing_settings()
            .effective_running_session_switch_policy();
        self.moves_threads()
            && policy == RunningSessionSwitchPolicy::Restart
            && card.archived_at.is_none()
            && card.settled_at.is_none()
            && self
                .failover_account(
                    card.engine.provider_instance_id.as_str(),
                    Some(&card.engine.model_selection.model),
                    &BTreeSet::new(),
                )
                .account
                .is_some()
    }

    /// A turn of this thread ends at a limit. True when another account is ready, so the runner is about to move it.
    /// It then counts as failing over until [Self::end_failover]. Called before the end is in the log, so whoever
    /// reads it there finds the mark.
    pub fn expect_failover(&self, card: &ThreadCard) -> bool {
        let ready = self.can_fail_over(card);
        if ready {
            self.failing_over().insert(card.id.clone(), Instant::now());
        }
        ready
    }

    /// The runner stopped: nothing moves any more.
    pub fn end_failovers(&self) {
        self.failing_over().clear();
    }

    /// Waits until the thread moved or stays stopped. The runner decides that in one try.
    pub async fn failover_decided(&self, thread: &ThreadId) {
        while self.is_failing_over(thread) {
            tokio::time::sleep(DECIDED_CHECK).await;
        }
    }

    /// The message that carries on a run that just ended, once it is decided whether its thread goes on with another
    /// account. Everyone who waits for a run asks this before calling its end the last word.
    pub async fn carried_on(
        &self,
        store: &Arc<dyn ThreadStore>,
        thread: &ThreadId,
        ended: (&RunId, &RunOutcome),
        input: Option<&InputId>,
    ) -> Option<InputId> {
        if !matches!(ended.1, RunOutcome::Failed | RunOutcome::Interrupted) {
            return None;
        }
        self.failover_decided(thread).await;
        let (store, thread) = (store.clone(), thread.clone());
        let (run, input) = (ended.0.clone(), input.cloned());
        tokio::task::spawn_blocking(move || {
            let lines = store.read_after(&thread, 0).ok()?;
            account_move::carried_on(&lines, &run, input.as_ref())
        })
        .await
        .ok()
        .flatten()
    }

    /// Whether a usage limit is settled without a person: its thread went on with another account. Waits while that
    /// is not decided. Every other request needs one.
    pub async fn limit_passes(
        &self,
        store: &Arc<dyn ThreadStore>,
        thread: &ThreadId,
        request: &RequestOpened,
    ) -> bool {
        if request.kind != RequestKind::UsageLimit {
            return false;
        }
        loop {
            // Read on both sides of the log: the mark can come or go while it is read.
            let before = self.is_failing_over(thread);
            let Some((card, fold)) = store.card_and_fold(thread) else {
                return true;
            };
            let open = fold.open_requests.iter();
            if !open
                .map(|r| &r.request_id)
                .any(|id| id == &request.request_id)
            {
                return true;
            }
            let deciding = before || self.is_failing_over(thread);
            let runs = fold.active_run_id.is_some();
            if !(deciding || runs && self.can_fail_over(&card)) {
                return false;
            }
            let check = if deciding {
                DECIDED_CHECK
            } else {
                RUNNING_CHECK
            };
            tokio::time::sleep(check).await;
        }
    }

    pub fn is_failing_over(&self, thread: &ThreadId) -> bool {
        let since = self.failing_over().get(thread).copied();
        since.is_some_and(|since| since.elapsed() < DECIDED_WITHIN)
    }

    /// The thread moved, or it stays stopped after all.
    pub fn end_failover(&self, thread: &ThreadId) {
        self.failing_over().remove(thread);
    }

    /// The threads with work on another account of to's provider.
    pub(super) fn threads_elsewhere(&self, host: &dyn ProvidersHost, to: &str) -> Vec<ThreadId> {
        let accounts: BTreeSet<String> = {
            let state = self.locked();
            let Some(target) = state.instances.iter().find(|i| i.instance_id == to) else {
                return Vec::new();
            };
            state
                .instances
                .iter()
                .filter(|i| i.instance_id != to && same_provider(i, target))
                .map(|i| i.instance_id.clone())
                .collect()
        };
        if accounts.is_empty() {
            return Vec::new();
        }
        let mut threads = Vec::new();
        for card in host.store().cards() {
            if has_work(&card) && accounts.contains(card.engine.provider_instance_id.as_str()) {
                threads.push(card.id);
            }
        }
        threads
    }

    /// Whether a thread can go on with this account now: on, checked, signed in, not paused and not at a limit.
    pub fn can_take_over(&self, instance_id: &str, model: Option<&str>) -> bool {
        let settings = self.listing_settings();
        let state = self.locked();
        let Some(instance) = state
            .instances
            .iter()
            .find(|i| i.instance_id == instance_id)
        else {
            return false;
        };
        let Some(probe) = state.probes.get(instance_id) else {
            return false;
        };
        instance.enabled
            && self.check_instance_allowed(instance).is_ok()
            && usable(probe)
            && takes_work(&self.health_in(&state, &settings, instance, &probe.auth, model))
    }

    /// The person made to the default of driver. Its threads elsewhere move with it, or are only counted when the
    /// person is asked each time. None when there are none or they stay.
    pub(super) fn default_moved(
        &self,
        host: &dyn ProvidersHost,
        settings: &HostSettings,
        driver: &str,
        to: &str,
    ) -> Option<u32> {
        let policy = settings.effective_running_session_switch_policy();
        if policy == RunningSessionSwitchPolicy::Keep
            || !self.moves_threads()
            || !self.can_take_over(to, None)
        {
            return None;
        }
        let threads = self.threads_elsewhere(host, to);
        let count = u32::try_from(threads.len()).ok().filter(|n| *n > 0)?;
        if policy == RunningSessionSwitchPolicy::Restart {
            self.send_move(AccountMove {
                driver: driver.to_owned(),
                to: to.to_owned(),
                threads,
                follows_default: true,
            });
        }
        Some(count)
    }

    /// The settings command changed account settings: shows them in the providers list, and lets the threads of
    /// each driver with another default than before follow it.
    pub fn accounts_changed(&self, host: &dyn ProvidersHost, before: &HostSettings) {
        self.publish(host);
        let now = self.listing_settings();
        let drivers: BTreeSet<&String> = before
            .driver_default_accounts
            .keys()
            .chain(now.driver_default_accounts.keys())
            .collect();
        for driver in drivers {
            let to = default_account(&now, driver);
            if to != default_account(before, driver) {
                self.default_moved(host, &now, driver, to);
            }
        }
    }

    /// The account a thread that reached the limit of current goes on with: the driver's default when it can, else the
    /// next ready one in the person's order. at_limit are the accounts already tried for this work. An API key account
    /// is left out while the person excludes them, also when it is the default: a thread that moves by itself must not
    /// start to bill. The second entry of an account at its limit is no way out.
    pub fn failover_account(
        &self,
        current: &str,
        model: Option<&str>,
        at_limit: &BTreeSet<String>,
    ) -> Failover {
        let Some(own) = self.instance(current) else {
            return Failover::default();
        };
        let settings = self.listing_settings();
        if !self
            .auto_switch_policy_for(
                &own.driver,
                own.acp_agent_id.as_deref(),
                Some(current),
                super::auto_switch_policy::AutoSwitchScope::InteractiveChat,
            )
            .is_allowed()
        {
            return Failover::default();
        }
        let model = model.filter(|m| *m != "default");
        let among = |i: &ProviderInstance| same_provider(i, &own);
        let mut candidates = self.account_candidates(&settings, &among, model);
        if settings.exclude_api_keys_from_auto_switch {
            self.leave_out_paid(&among, &mut candidates, None);
            candidates.retain(|c| !c.api_key);
        }
        let used_up = |id: &str| id == current || at_limit.contains(id);
        let twin_of = |id: &str| {
            candidates
                .iter()
                .find(|c| c.instance_id == id)
                .and_then(|c| c.health.duplicate_of_instance_id.as_ref())
                .map(ToString::to_string)
        };
        let mut twins: BTreeSet<String> = at_limit
            .iter()
            .map(String::as_str)
            .chain([current])
            .filter_map(twin_of)
            .collect();
        for c in &candidates {
            if twin_of(&c.instance_id).is_some_and(|of| used_up(&of) || twins.contains(&of)) {
                twins.insert(c.instance_id.clone());
            }
        }
        candidates.retain(|c| !used_up(&c.instance_id) && !twins.contains(&c.instance_id));
        let mut unchecked = Vec::new();
        {
            let state = self.locked();
            candidates.retain(|c| match state.probes.get(&c.instance_id) {
                Some(probe) => usable(probe),
                None => {
                    unchecked.push(c.instance_id.clone());
                    false
                }
            });
        }
        let order = settings
            .provider_account_order
            .get(&own.driver)
            .map_or(&[][..], Vec::as_slice);
        let account = choose(
            default_account(&settings, &own.driver),
            order,
            &candidates,
            settings.exclude_api_keys_from_auto_switch,
            true,
            |_| true,
        )
        .chosen_instance_id;
        Failover { account, unchecked }
    }
}

/// Whether the last check found the account installed, working and not signed out.
fn usable(probe: &ProviderProbeResult) -> bool {
    probe.installed
        && !matches!(
            probe.status,
            ServerProviderState::Error | ServerProviderState::Disabled
        )
        && probe.auth.status != ServerProviderAuthStatus::Unauthenticated
}

#[cfg(test)]
#[path = "account_moves_tests.rs"]
mod tests;
