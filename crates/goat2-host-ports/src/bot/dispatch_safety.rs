//! Bot dispatch safety that holds whether or not the work ledger's switch is on.
//!
//! The work ledger ([super::work_ledger]) and its supervisor decide every delegation of a bot
//! while the watchdog switch is on. Two of its answers are safety, not throughput, and must hold
//! with the switch off too:
//!
//! - [DispatchDedup::SharedInflightResult]: a request for work the bot already runs, or that a
//!   call of this process is starting right now, starts nothing; it gets the worker that runs it.
//! - [DispatchGuard::UserStopCooldown]: work the person stopped stays stopped for the cooldown
//!   (24 hours) whoever asks again (the bot, a routine, another machine), unless the person
//!   resumes it ([crate::bot::work_ledger::WorkOrigin::Person] with `resume`).
//!
//! With the switch off there is no supervisor to keep ledger entries current, so this gate reads
//! the workers the host's store shows ([KnownWorker]) and keeps only what the store cannot show:
//! the starts under way in this process ([InflightClaims]). Every decision takes the time as an
//! argument, so a test gets the same answer every run.

use std::collections::BTreeMap;

use goat2_contracts::{BotId, ThreadId};
use serde::{Deserialize, Serialize};

use super::work_ledger::{Admission, WorkOrigin, normalize_work_key};

/// A duplicate request: nothing new starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum DispatchDedup {
    /// The same work already runs (or is starting) for this bot. With a thread, the caller sends
    /// what its request adds there; without one the start is still under way.
    SharedInflightResult {
        existing_thread_id: Option<ThreadId>,
    },
}

/// A request the person's own decision refuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum DispatchGuard {
    /// The person stopped this work; it stays stopped until `until_ms`.
    UserStopCooldown { until_ms: i64 },
}

/// What the safety gate decided for one delegation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DispatchVerdict {
    /// Start it (a claim is held for it until the start settles).
    Proceed,
    Dedup(DispatchDedup),
    Guard(DispatchGuard),
}

impl Admission {
    /// The safety part of a ledger decision: its duplicate join or the person's stop. None for
    /// the throughput answers (start, queued, fan-out pause).
    pub fn safety_verdict(&self) -> Option<DispatchVerdict> {
        match self {
            Admission::JoinedNote { existing_thread_id } => Some(DispatchVerdict::Dedup(
                DispatchDedup::SharedInflightResult {
                    existing_thread_id: existing_thread_id.clone(),
                },
            )),
            Admission::StoppedAgain { until_ms } => {
                Some(DispatchVerdict::Guard(DispatchGuard::UserStopCooldown {
                    until_ms: *until_ms,
                }))
            }
            Admission::Start { .. } | Admission::Queued { .. } | Admission::FanoutPaused { .. } => {
                None
            }
        }
    }
}

/// A worker of the bot as the host's store shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownWorker {
    pub thread_id: ThreadId,
    /// Its title as a work key ([normalize_work_key]).
    pub work_key: String,
    /// Queued, running or waiting on the person: a request for its key joins it.
    pub live: bool,
    /// When the person stopped its latest run (None: it was not stopped by the person).
    pub stopped_by_person_at_ms: Option<i64>,
    /// When its latest run ended (None: unknown or never ran). Only the newest ended worker of a
    /// key tells the person's latest decision on it: one the person resumed and let finish lifts
    /// an older stop on the same key.
    pub ended_at_ms: Option<i64>,
}

impl KnownWorker {
    /// A worker whose title is `title`, keyed the way the ledger keys work.
    pub fn new(
        thread_id: ThreadId,
        title: &str,
        live: bool,
        stopped_by_person_at_ms: Option<i64>,
    ) -> Self {
        Self {
            thread_id,
            work_key: normalize_work_key(title),
            live,
            stopped_by_person_at_ms,
            ended_at_ms: stopped_by_person_at_ms,
        }
    }

    /// The worker's latest run ended at `at` (a person's stop is such an end too).
    pub fn ended_at(mut self, at: Option<i64>) -> Self {
        self.ended_at_ms = at.or(self.stopped_by_person_at_ms);
        self
    }
}

/// One delegation asked of the gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafetyRequest<'a> {
    pub bot_id: &'a BotId,
    pub work_key: &'a str,
    pub origin: WorkOrigin,
    /// The person's explicit resume (ignored unless `origin` is Person).
    pub resume: bool,
    /// The request's durable key: a retry of the same request while its start is under way gets
    /// the same claim, never a second start.
    pub request_id: &'a str,
}

/// What the gate knows of the person's stops besides the store: stop records the ledger kept
/// (an earlier run with the switch on, an explicit stop) and the person's resumes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StopFacts {
    /// Until when a stop record blocks the key (None: no record in force).
    pub recorded_until_ms: Option<i64>,
    /// When the person last resumed the key (None: never).
    pub resumed_at_ms: Option<i64>,
}

/// A start under way in this process for `(bot, work_key)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InflightClaim {
    pub request_id: String,
    /// The worker once it exists.
    pub thread_id: Option<ThreadId>,
}

/// The starts under way in this process, one per `(bot, work_key)`. Not stored: a start dies
/// with its process, and after a restart the store shows the worker it made, if any.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InflightClaims {
    claims: BTreeMap<(BotId, String), InflightClaim>,
}

impl InflightClaims {
    pub fn get(&self, bot: &BotId, work_key: &str) -> Option<&InflightClaim> {
        self.claims
            .get(&(bot.clone(), normalize_work_key(work_key)))
    }

    pub fn len(&self) -> usize {
        self.claims.len()
    }

    pub fn is_empty(&self) -> bool {
        self.claims.is_empty()
    }

    /// The claimed start made its worker.
    pub fn bind(&mut self, bot: &BotId, work_key: &str, request_id: &str, thread: &ThreadId) {
        if let Some(c) = self
            .claims
            .get_mut(&(bot.clone(), normalize_work_key(work_key)))
            && c.request_id == request_id
        {
            c.thread_id = Some(thread.clone());
        }
    }

    /// The claimed start settled (its worker accepted its task, or nothing started): the store
    /// shows the worker from here. Only the claim's own request releases it.
    pub fn release(&mut self, bot: &BotId, work_key: &str, request_id: &str) -> bool {
        let key = (bot.clone(), normalize_work_key(work_key));
        if self
            .claims
            .get(&key)
            .is_some_and(|c| c.request_id == request_id)
        {
            self.claims.remove(&key);
            return true;
        }
        false
    }
}

/// The person's stop of `work_key` in force at `now_ms`: the latest of a stop record and a stop
/// the store shows on the key's newest ended worker, unless the person resumed it since.
fn user_stop_until(
    work_key: &str,
    workers: &[KnownWorker],
    stops: StopFacts,
    cooldown_ms: i64,
    now_ms: i64,
) -> Option<i64> {
    let resumed = stops.resumed_at_ms.unwrap_or(i64::MIN);
    let seen = workers
        .iter()
        .filter(|w| w.work_key == work_key && !w.live)
        .max_by_key(|w| w.ended_at_ms.unwrap_or(i64::MIN))
        .and_then(|w| w.stopped_by_person_at_ms)
        .filter(|at| *at > resumed)
        .map(|at| at.saturating_add(cooldown_ms));
    let recorded = stops.recorded_until_ms;
    seen.into_iter()
        .chain(recorded)
        .filter(|until| *until > now_ms)
        .max()
}

/// Decide one delegation: the person's stop first, then a live worker of the same key, then a
/// start of the same key under way in this process; otherwise claim the key and proceed. The
/// caller holds the lock that guards `claims` while it reads `workers`, so two requests can
/// never both proceed for one key.
pub fn decide(
    req: &SafetyRequest<'_>,
    workers: &[KnownWorker],
    stops: StopFacts,
    claims: &mut InflightClaims,
    cooldown_ms: i64,
    now_ms: i64,
) -> DispatchVerdict {
    let key = normalize_work_key(req.work_key);
    let person_resumes = req.origin == WorkOrigin::Person && req.resume;
    if !person_resumes
        && let Some(until_ms) = user_stop_until(&key, workers, stops, cooldown_ms, now_ms)
    {
        return DispatchVerdict::Guard(DispatchGuard::UserStopCooldown { until_ms });
    }
    if let Some(w) = workers.iter().find(|w| w.live && w.work_key == key) {
        return DispatchVerdict::Dedup(DispatchDedup::SharedInflightResult {
            existing_thread_id: Some(w.thread_id.clone()),
        });
    }
    let slot = (req.bot_id.clone(), key);
    if let Some(c) = claims.claims.get(&slot) {
        return DispatchVerdict::Dedup(DispatchDedup::SharedInflightResult {
            existing_thread_id: c.thread_id.clone(),
        });
    }
    claims.claims.insert(
        slot,
        InflightClaim {
            request_id: req.request_id.to_owned(),
            thread_id: None,
        },
    );
    DispatchVerdict::Proceed
}

#[cfg(test)]
#[path = "dispatch_safety_tests.rs"]
mod tests;
