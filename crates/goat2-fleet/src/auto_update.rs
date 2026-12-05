//! Automatic runtime and GOAT 2 server updates: the policy each host's supervisor follows for its
//! own machine (GOAT 1 parity: apps/server/src/cloud/autoUpdate.ts:28-30 check/activation
//! cadence, autoUpdatePolicy.ts:33-48 eligibility and failed-target memory, and the OpenCodex
//! rule "a Child never runs ahead of its Home", hub/opencodexUpdatePlan.ts:93-99 @ origin/dev).
//!
//! Every GOAT 2 host updates only itself, so the update runs where the files are, on macOS,
//! Linux and Windows alike, and never over another machine's running work. A machine updates
//! only while it has no busy thread. An OpenCodex Child follows its Home for OpenCodex and the
//! provider CLIs: it takes the Home's runtime switch and moves OpenCodex only to the version the
//! Home already runs. The GOAT 2 server is not an OpenCodex matter: like GOAT 1's server loop
//! (autoUpdate.ts:104-216, which reads only `automaticServerUpdates`), it follows this machine's
//! own server switch whatever its OpenCodex role, and a failing runtime never holds it back.
//!
//! Pure: no clock, no I/O. The host feeds it what it observed and executes what it returns.

use std::collections::BTreeMap;

/// How often a supervisor wakes: busy machines and backoffs are re-checked at this pace
/// (GOAT 1 `ACTIVATION_INTERVAL`, autoUpdate.ts:30).
pub const ACTIVATION_INTERVAL_MS: u64 = 10 * 60 * 1000;
/// How often the release feeds are read when nothing is pending (GOAT 1 checks every 6 h,
/// autoUpdate.ts:29; GOAT 2 reads cached feeds hourly so a release reaches the fleet sooner).
pub const CHECK_INTERVAL_MS: u64 = 60 * 60 * 1000;
/// Longest wait between retries of a failing update.
pub const MAX_BACKOFF_MS: u64 = 6 * 60 * 60 * 1000;
/// Failed attempts at one target version before the supervisor leaves it to a person; a newer
/// release starts over (GOAT 1 never retries a failed target automatically, autoUpdatePolicy.ts:46).
pub const MAX_ATTEMPTS_PER_TARGET: u32 = 3;

/// What an update candidate replaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ItemKind {
    /// A provider CLI (codex, claude, agy, ...): no ordering between machines.
    ProviderCli,
    /// OpenCodex: a Child follows its Home.
    OpenCodex,
    /// This machine's GOAT 2 server: a Child follows its Home.
    Server,
}

/// One update this machine could take, as the fleet check reported it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// The fleet check row id (`local:codex`, `local:server`).
    pub id: String,
    pub kind: ItemKind,
    /// What people call it (`Codex`, `GOAT 2 server`).
    pub label: String,
    pub from_version: Option<String>,
    pub to_version: String,
}

/// This machine's OpenCodex role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Home,
    Child,
}

/// What a Child knows of its Home.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HomeView {
    /// The Home's OpenCodex version, when its row was read.
    pub opencodex_version: Option<String>,
    /// The Home's GOAT 2 server version, when its row was read.
    pub server_version: Option<String>,
}

/// The two switches (GOAT 1 `automaticServerUpdates`, settings.ts:1219, default on).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Switches {
    pub runtimes: bool,
    pub servers: bool,
}

/// Failed attempts per target, and when the next attempt may run.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Memory {
    /// `<candidate id>@<to version>` -> failed attempts at that exact target.
    pub failures: BTreeMap<String, u32>,
    /// No update starts before this time (backoff after a failure).
    pub not_before_ms: u64,
}

fn target_key(candidate: &Candidate) -> String {
    format!("{}@{}", candidate.id, candidate.to_version)
}

/// The [Memory::failures] key of `candidate`'s target (`<candidate id>@<to version>`).
#[must_use]
pub fn failure_key(candidate: &Candidate) -> String {
    target_key(candidate)
}

/// Whether failures recorded by the GOAT 2 build `recorded_by` still count for the build
/// `updater` now running. How a runtime is updated is part of the build, so a build that updates
/// differently gets its own [MAX_ATTEMPTS_PER_TARGET] tries at a target an older build gave up on
/// (owner report 2026-12-05: a build that ran npm against a copy that never runs held Codex 0.174.0
/// on every cc VM). Failures from before builds were recorded never carry over.
#[must_use]
pub fn failures_carry_over(recorded_by: Option<&str>, updater: &str) -> bool {
    recorded_by.is_some_and(|build| same_version(build, updater))
}

/// Why a candidate does not run this round.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Held {
    /// Its switch is off.
    SwitchedOff,
    /// It failed [MAX_ATTEMPTS_PER_TARGET] times at this version; a person can still update it.
    GaveUp { attempts: u32 },
    /// A Child waits until its Home runs this version.
    WaitingForHome,
    /// A Home waits to restart OpenCodex until none of its Children is working (GOAT 1 moves a
    /// Home only in a window where every Child is idle, opencodexUpdatePlan.ts:90-99).
    WaitingForChildren,
    /// OpenCodex is installed but its Home/Child role could not be read: OpenCodex is never
    /// updated on a guess (this could be a Child running ahead of its Home).
    RoleUnknown,
    /// This target failed recently and waits until then before it is tried again; other targets
    /// of the same machine go on.
    BackingOff { until_ms: u64 },
}

/// Why nothing runs this round.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wait {
    /// Both switches are off.
    Off,
    /// Threads are working on this machine; updates wait for them (never mid-run).
    Busy { threads: u32 },
    /// The machine's activity could not be read, which counts as busy.
    ActivityUnknown,
    /// A failed update is backing off until then.
    BackingOff { until_ms: u64 },
}

/// What the supervisor does this round.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Candidates to update now; empty when [Plan::wait] is set or nothing is due.
    pub apply: Vec<Candidate>,
    /// Candidates kept back, with why.
    pub held: Vec<(Candidate, Held)>,
    pub wait: Option<Wait>,
}

/// The switches a machine follows: a Child takes its Home's runtime switch, and a Child that
/// cannot read it updates no runtime (fail closed: its Home may have turned them off). The server
/// switch is always the machine's own (GOAT 1 `automaticServerUpdates` is per server).
#[must_use]
pub fn effective_switches(own: Switches, role: Option<Role>, home: Option<Switches>) -> Switches {
    match (role, home) {
        (Some(Role::Child), Some(home)) => Switches {
            runtimes: home.runtimes,
            servers: own.servers,
        },
        (Some(Role::Child), None) => Switches {
            runtimes: false,
            servers: own.servers,
        },
        _ => own,
    }
}

/// What this machine's round knows: its activity, its OpenCodex role, its Home (for a Child) and
/// its Children's activity (for a Home).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Context<'a> {
    /// Threads working here; None = unknown, which counts as busy.
    pub busy_threads: Option<u32>,
    pub role: Option<Role>,
    pub home: Option<&'a HomeView>,
    /// For a Home: threads working on all its Children together; None when any Child's activity
    /// is unknown.
    pub children_busy: Option<u32>,
}

/// Decides one round for this machine.
#[must_use]
pub fn plan_round(
    switches: Switches,
    context: &Context<'_>,
    candidates: &[Candidate],
    memory: &Memory,
    now_ms: u64,
) -> Plan {
    let Context {
        busy_threads,
        role,
        home,
        children_busy,
    } = *context;
    let mut plan = Plan {
        apply: Vec::new(),
        held: Vec::new(),
        wait: None,
    };
    if !switches.runtimes && !switches.servers {
        plan.wait = Some(Wait::Off);
        return plan;
    }
    let mut backing_off: Vec<(Candidate, Held)> = Vec::new();
    for candidate in candidates {
        let on = match candidate.kind {
            ItemKind::Server => switches.servers,
            ItemKind::ProviderCli | ItemKind::OpenCodex => switches.runtimes,
        };
        let attempts = memory
            .failures
            .get(&target_key(candidate))
            .copied()
            .unwrap_or(0);
        let held = if !on {
            Some(Held::SwitchedOff)
        } else if attempts >= MAX_ATTEMPTS_PER_TARGET {
            Some(Held::GaveUp { attempts })
        } else if role.is_none() && candidate.kind == ItemKind::OpenCodex {
            Some(Held::RoleUnknown)
        } else if role == Some(Role::Child) && !home_runs(home, candidate) {
            Some(Held::WaitingForHome)
        } else if candidate.kind == ItemKind::OpenCodex
            && role == Some(Role::Home)
            && children_busy != Some(0)
        {
            Some(Held::WaitingForChildren)
        } else if attempts > 0 && now_ms < memory.not_before_ms {
            backing_off.push((
                candidate.clone(),
                Held::BackingOff {
                    until_ms: memory.not_before_ms,
                },
            ));
            continue;
        } else {
            None
        };
        match held {
            Some(reason) => plan.held.push((candidate.clone(), reason)),
            None => plan.apply.push(candidate.clone()),
        }
    }
    if plan.apply.is_empty() && backing_off.is_empty() {
        return plan;
    }
    let only_backing_off = plan.apply.is_empty();
    plan.held.extend(backing_off);
    let wait = match busy_threads {
        None => Some(Wait::ActivityUnknown),
        Some(threads) if threads > 0 => Some(Wait::Busy { threads }),
        Some(_) if only_backing_off => Some(Wait::BackingOff {
            until_ms: memory.not_before_ms,
        }),
        Some(_) => None,
    };
    if wait.is_some() {
        plan.wait = wait;
        plan.apply.clear();
    }
    plan
}

/// A Child moves OpenCodex only to the version its Home already runs.
fn home_runs(home: Option<&HomeView>, candidate: &Candidate) -> bool {
    let home_version = match candidate.kind {
        // The server is not ordered by OpenCodex roles (module docs).
        ItemKind::ProviderCli | ItemKind::Server => return true,
        ItemKind::OpenCodex => home.and_then(|h| h.opencodex_version.as_deref()),
    };
    home_version.is_some_and(|v| same_version(v, &candidate.to_version))
}

fn same_version(a: &str, b: &str) -> bool {
    let trim = |v: &str| v.trim().trim_start_matches('v').to_owned();
    trim(a) == trim(b)
}

/// Wait before the next attempt after `attempts` consecutive failures: the activation
/// interval, doubling, at most [MAX_BACKOFF_MS].
#[must_use]
pub fn backoff_ms(attempts: u32) -> u64 {
    let doublings = attempts.saturating_sub(1).min(16);
    ACTIVATION_INTERVAL_MS
        .saturating_mul(1u64 << doublings)
        .min(MAX_BACKOFF_MS)
}

/// Records the outcome of one round's updates: a success clears its target's failures, a failure
/// counts against its target and sets when failed targets may run again. A round without a new
/// failure keeps that time while other targets still have failures (a server success never cuts a
/// failing runtime's backoff short).
pub fn record_round(memory: &mut Memory, outcomes: &[(Candidate, bool)], now_ms: u64) {
    let mut worst = 0;
    for (candidate, ok) in outcomes {
        let key = target_key(candidate);
        if *ok {
            memory.failures.remove(&key);
        } else {
            let attempts = memory.failures.entry(key).or_insert(0);
            *attempts += 1;
            worst = worst.max(*attempts);
        }
    }
    // Forget targets for rows that moved on (a newer release replaces an old failed target).
    let live: Vec<String> = outcomes.iter().map(|(c, _)| c.id.clone()).collect();
    memory.failures.retain(|key, _| {
        let id = key.rsplit_once('@').map_or(key.as_str(), |(id, _)| id);
        !live.contains(&id.to_owned()) || outcomes.iter().any(|(c, _)| &target_key(c) == key)
    });
    memory.not_before_ms = if worst > 0 {
        now_ms.saturating_add(backoff_ms(worst))
    } else if memory.failures.is_empty() {
        0
    } else {
        memory.not_before_ms
    };
}

#[cfg(test)]
#[path = "auto_update/tests.rs"]
mod tests;
