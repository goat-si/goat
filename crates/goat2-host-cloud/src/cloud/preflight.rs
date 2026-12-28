//! What is known about repository access, per account, and when a provider may be asked again.
//!
//! One slot per (holder machine, provider, account), with one answer per repository and branch in it. One check runs per
//! slot at a time. A provider's request to wait is kept apart from the answers, so forgetting answers never ends it. A slot also keeps
//! the models the provider named for the account, which belong to its sign-in as the answers do.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use chrono::{DateTime, Utc};
use goat2_contracts::{
    CloudAgentInvalidateReasonKnown as Reason, CloudAgentModel, CloudAgentProviderIdKnown,
    CloudAgentRepoAccess, CloudAgentRepoVisibility,
};
use tokio::time::Instant;

use super::repos::Repository;
use crate::drivers::{DriverError, ProbedRepo};

const REACHABLE_FOR: Duration = Duration::from_secs(5 * 60);
const REFUSED_FOR: Duration = Duration::from_secs(60);
const FIRST_BACKOFF: Duration = Duration::from_secs(5);
const MAX_BACKOFF: Duration = Duration::from_secs(5 * 60);
const MAX_RETRY_AFTER: Duration = Duration::from_secs(60 * 60);
const MAX_SLOTS: usize = 64;
const MAX_ANSWERS: usize = 256;

/// Whose answers these are.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SlotKey {
    pub holder: String,
    pub provider: CloudAgentProviderIdKnown,
    pub account: String,
}

/// A number no slot had before, so a slot that is made anew is never taken for the one that was there.
fn next_epoch() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Ordering::Relaxed)
}

/// The sign-in and the epoch of a slot when a call to its provider began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mark {
    generation: Option<u64>,
    epoch: u64,
}

struct Answer {
    probed: ProbedRepo,
    /// The slot's count of finished checks when this one was stored.
    round: u64,
    at: DateTime<Utc>,
    until: Instant,
}

struct Slot {
    answers: HashMap<Repository, Answer>,
    /// Empty until the provider named some.
    models: Vec<CloudAgentModel>,
    /// The sign-in the answers belong to.
    generation: Option<u64>,
    /// Another one when answers are dropped, so a check that was running then stores nothing.
    epoch: u64,
    rounds: u64,
    wait_until: Option<Instant>,
    failures: u32,
    used: Instant,
    gate: Arc<tokio::sync::Mutex<()>>,
}

impl Slot {
    fn new(generation: Option<u64>) -> Self {
        Self {
            answers: HashMap::new(),
            models: Vec::new(),
            generation,
            epoch: next_epoch(),
            rounds: 0,
            wait_until: None,
            failures: 0,
            used: Instant::now(),
            gate: Arc::default(),
        }
    }

    fn forget(&mut self) {
        self.answers.clear();
        self.epoch = next_epoch();
    }

    fn waits(&self) -> Option<Duration> {
        let left = self.wait_until?.checked_duration_since(Instant::now())?;
        (!left.is_zero()).then_some(left)
    }

    fn store(&mut self, repo: Repository, probed: ProbedRepo) {
        let keep = match probed.access {
            CloudAgentRepoAccess::Accessible => REACHABLE_FOR,
            // For the callers that waited for this check, and for nobody after them.
            CloudAgentRepoAccess::UnknownUnverified | CloudAgentRepoAccess::Unknown(_) => {
                Duration::ZERO
            }
            _ => REFUSED_FOR,
        };
        let now = Instant::now();
        if self.answers.len() >= MAX_ANSWERS {
            self.answers.retain(|_, answer| answer.until > now);
        }
        while self.answers.len() >= MAX_ANSWERS {
            let first = self.answers.iter().min_by_key(|(_, answer)| answer.until);
            let Some(first) = first.map(|(repo, _)| repo.clone()) else {
                break;
            };
            self.answers.remove(&first);
        }
        let answer = Answer {
            probed,
            round: self.rounds,
            at: Utc::now(),
            until: now + keep,
        };
        self.answers.insert(repo, answer);
    }
}

/// The answer to [PreflightCache::check].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    /// One per repository, in order.
    pub repos: Vec<ProbedRepo>,
    /// The provider was not asked.
    pub cached: bool,
    /// When the oldest answer was read.
    pub at: DateTime<Utc>,
    /// How long the provider is not asked again.
    pub wait: Option<Duration>,
}

fn unverified() -> ProbedRepo {
    ProbedRepo {
        access: CloudAgentRepoAccess::UnknownUnverified,
        basis: None,
        visibility: CloudAgentRepoVisibility::Unverified,
        action_url: None,
    }
}

#[derive(Default)]
pub struct PreflightCache {
    slots: Mutex<HashMap<SlotKey, Slot>>,
}

impl PreflightCache {
    fn slots(&self) -> MutexGuard<'_, HashMap<SlotKey, Slot>> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs f on the account's slot. A slot of an earlier sign-in starts over, its wait included.
    fn with<T>(&self, key: &SlotKey, generation: Option<u64>, f: impl FnOnce(&mut Slot) -> T) -> T {
        let mut slots = self.slots();
        if !slots.contains_key(key) && slots.len() >= MAX_SLOTS {
            // Never a slot that is being checked or that has to wait.
            let idle = slots
                .iter()
                .filter(|(_, slot)| Arc::strong_count(&slot.gate) == 1 && slot.waits().is_none())
                .min_by_key(|(_, slot)| slot.used);
            if let Some(idle) = idle.map(|(key, _)| key.clone()) {
                slots.remove(&idle);
            }
        }
        let slot = slots
            .entry(key.clone())
            .or_insert_with(|| Slot::new(generation));
        if slot.generation != generation {
            slot.forget();
            slot.models.clear();
            slot.generation = generation;
            slot.wait_until = None;
            slot.failures = 0;
        }
        slot.used = Instant::now();
        f(slot)
    }

    /// Taken before the account's credential is read for a call, so that what the call learns is kept only for that sign-in.
    pub fn mark(&self, key: &SlotKey, generation: Option<u64>) -> Mark {
        let epoch = self.with(key, generation, |slot| slot.epoch);
        Mark { generation, epoch }
    }

    /// Keeps the models a provider named during a call that began at mark, unless the sign-in or the answers changed meanwhile. An
    /// empty list says nothing.
    pub fn learn(&self, key: &SlotKey, mark: Mark, models: Vec<CloudAgentModel>) {
        let mut slots = self.slots();
        let slot = slots.get_mut(key);
        let same =
            |slot: &&mut Slot| (slot.generation, slot.epoch) == (mark.generation, mark.epoch);
        if let Some(slot) = slot.filter(same)
            && !models.is_empty()
        {
            slot.models = models;
        }
    }

    /// The models named for the sign-in of generation. Makes no slot, so looking at every account pushes none out.
    pub fn models(&self, key: &SlotKey, generation: Option<u64>) -> Vec<CloudAgentModel> {
        let slots = self.slots();
        let slot = slots.get(key).filter(|slot| slot.generation == generation);
        slot.map(|slot| slot.models.clone()).unwrap_or_default()
    }

    /// The answer when everything is known or the provider may not be asked, else the repositories to ask about. An answer
    /// of a check that ended after this caller came (asked) always counts, also one that is too uncertain to keep. A
    /// refresh takes no older one, unless the provider has to be left alone.
    fn known(
        &self,
        key: &SlotKey,
        generation: Option<u64>,
        repos: &[Repository],
        asked: u64,
        refresh: bool,
    ) -> Result<Checked, Vec<Repository>> {
        self.with(key, generation, |slot| {
            let now = Instant::now();
            let wait = slot.waits();
            let found: Vec<_> = repos
                .iter()
                .map(|repo| {
                    slot.answers.get(repo).filter(|answer| {
                        answer.round > asked || (answer.until > now && (wait.is_some() || !refresh))
                    })
                })
                .collect();
            let missing: Vec<_> = (repos.iter().zip(&found))
                .filter(|(_, answer)| answer.is_none())
                .map(|(repo, _)| repo.clone())
                .collect();
            if !missing.is_empty() && wait.is_none() {
                return Err(missing);
            }
            Ok(Checked {
                at: (found.iter().flatten().map(|answer| answer.at))
                    .min()
                    .unwrap_or_else(Utc::now),
                repos: (found.iter())
                    .map(|answer| answer.map_or_else(unverified, |a| a.probed.clone()))
                    .collect(),
                cached: missing.is_empty(),
                wait,
            })
        })
    }

    /// The access of an account to repos. probe asks the provider about the ones that are not known. generation reads the
    /// account's sign-in now, and is read again after the probe.
    pub async fn check<F, Fut>(
        &self,
        key: &SlotKey,
        repos: &[Repository],
        refresh: bool,
        deadline: Instant,
        generation: impl Fn() -> Option<u64>,
        probe: F,
    ) -> Checked
    where
        F: FnOnce(Vec<Repository>) -> Fut,
        Fut: Future<Output = Result<Vec<ProbedRepo>, DriverError>>,
    {
        let nothing = || Checked {
            repos: vec![unverified(); repos.len()],
            cached: false,
            at: Utc::now(),
            wait: None,
        };
        let (gate, asked) = self.with(key, generation(), |slot| {
            (Arc::clone(&slot.gate), slot.rounds)
        });
        if let Ok(known) = self.known(key, generation(), repos, asked, refresh) {
            return known;
        }
        let Ok(_turn) = tokio::time::timeout_at(deadline, gate.lock()).await else {
            return nothing();
        };
        // Another caller may have asked the same meanwhile.
        let missing = match self.known(key, generation(), repos, asked, refresh) {
            Ok(known) => return known,
            Err(missing) => missing,
        };
        let before = generation();
        let epoch = self.with(key, before, |slot| slot.epoch);
        let mut account_refused = false;
        let result = match probe(missing.clone()).await {
            Ok(answers) if answers.len() == missing.len() => Ok(answers),
            Ok(_) => Err(DriverError::Unconfirmed("An answer is missing.".into())),
            // The account as a whole was refused, so no repository is reachable.
            Err(DriverError::AccessRefused(_)) => {
                account_refused = true;
                let refused = ProbedRepo {
                    access: CloudAgentRepoAccess::ReauthOrInstallNeeded,
                    ..unverified()
                };
                Ok(vec![refused; missing.len()])
            }
            Err(error) => Err(error),
        };
        self.with(key, generation(), |slot| {
            // The sign-in or the answers changed while the provider was asked: what it said may be out of date.
            let current = slot.generation == before && slot.epoch == epoch;
            slot.rounds += 1;
            let fresh: HashMap<_, _> = match result {
                Ok(answers) => {
                    slot.failures = 0;
                    slot.wait_until = None;
                    missing.into_iter().zip(answers).collect()
                }
                Err(error) => {
                    if slot.generation == before {
                        let wait = backoff(&error, slot.failures);
                        slot.failures += 1;
                        slot.wait_until = Some(Instant::now() + wait);
                    }
                    HashMap::new()
                }
            };
            if account_refused {
                slot.answers.clear();
            }
            if current {
                for (repo, probed) in &fresh {
                    slot.store(repo.clone(), probed.clone());
                }
            }
            let now = Instant::now();
            let kept = |repo| slot.answers.get(repo).filter(|answer| answer.until > now);
            Checked {
                repos: (repos.iter())
                    .map(|repo| {
                        fresh
                            .get(repo)
                            .or_else(|| kept(repo).map(|answer| &answer.probed))
                            .cloned()
                            .unwrap_or_else(unverified)
                    })
                    .collect(),
                cached: false,
                at: (repos
                    .iter()
                    .filter_map(|repo| kept(repo).map(|answer| answer.at)))
                .min()
                .unwrap_or_else(Utc::now),
                wait: slot.waits(),
            }
        })
    }

    /// Forgets answers, and returns how many accounts lost one. Coming back to the window drops refusals only, because a
    /// person may just have fixed them. No reason ends a provider's wait.
    pub fn invalidate(
        &self,
        reason: Reason,
        provider: Option<CloudAgentProviderIdKnown>,
        account: Option<&str>,
    ) -> u32 {
        let mut accounts = 0;
        for (key, slot) in self.slots().iter_mut() {
            if provider.is_some_and(|p| p != key.provider)
                || account.is_some_and(|a| a != key.account)
            {
                continue;
            }
            let before = slot.answers.len();
            slot.epoch = next_epoch();
            if reason == Reason::SignedIn {
                slot.models.clear();
            }
            match reason {
                Reason::WindowFocused => slot
                    .answers
                    .retain(|_, answer| answer.probed.access == CloudAgentRepoAccess::Accessible),
                Reason::Refresh | Reason::SignedIn | Reason::AccessRefused => slot.answers.clear(),
            }
            accounts += u32::from(slot.answers.len() < before);
        }
        accounts
    }

    #[cfg(test)]
    pub(super) fn sizes(&self) -> Vec<usize> {
        self.slots().values().map(|s| s.answers.len()).collect()
    }
}

fn backoff(error: &DriverError, failures: u32) -> Duration {
    if let DriverError::RateLimited {
        retry_after: Some(wait),
        ..
    } = error
    {
        return (*wait).clamp(FIRST_BACKOFF, MAX_RETRY_AFTER);
    }
    FIRST_BACKOFF
        .saturating_mul(1 << failures.min(6))
        .min(MAX_BACKOFF)
}
