//! Each supervisor updates its own host when idle or within an opted-in interruption window.
//! A Child must never upgrade OpenCodex ahead of Home. Server updates wait only a bounded time.
//! See v1 autoUpdatePolicy.ts:33-48 and opencodexUpdatePlan.ts:90-99.

use std::collections::{BTreeMap, BTreeSet};

/// How often the supervisor rechecks activity and backoff.
pub const ACTIVATION_INTERVAL_MS: u64 = 10 * 60 * 1000;
/// Release feed interval when nothing is pending.
pub const CHECK_INTERVAL_MS: u64 = 60 * 60 * 1000;
pub const MAX_BACKOFF_MS: u64 = 6 * 60 * 60 * 1000;
/// Maximum automatic attempts per target version.
pub const MAX_ATTEMPTS_PER_TARGET: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ItemKind {
    ProviderCli,
    OpenCodex,
    Server,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// The fleet check row id (`local:codex`, `local:server`).
    pub id: String,
    pub kind: ItemKind,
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
    pub opencodex_version: Option<String>,
    pub server_version: Option<String>,
    /// True if Home disabled automatic server updates or the wait for this release expired.
    pub server_wait_over: bool,
}

/// Maximum delay for a Child to let Home update its server first.
pub const MAX_HOME_SERVER_WAIT_MS: u64 = 6 * 60 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Switches {
    pub runtimes: bool,
    pub servers: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Memory {
    /// Failed attempts by [target_key].
    pub failures: BTreeMap<String, u32>,
    /// Earliest retry for failed targets. Other targets can proceed.
    pub not_before_ms: u64,
    /// Targets that already interrupted running work once.
    pub interrupted: BTreeSet<String>,
}

#[must_use]
pub fn target_key(candidate: &Candidate) -> String {
    format!("{}@{}", candidate.id, candidate.to_version)
}

/// Why a candidate does not run this round.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Held {
    /// Automatic updates for this item are disabled.
    SwitchedOff,
    /// Manual updates remain possible after automatic attempts run out.
    GaveUp { attempts: u32 },
    /// A Child waits until Home runs the target version.
    WaitingForHome,
    /// Home restarts OpenCodex only when all Children are known to be idle.
    WaitingForChildren,
    /// An unknown role blocks OpenCodex to avoid overtaking Home.
    RoleUnknown,
    /// Only failed targets wait for backoff.
    BackingOff { until_ms: u64 },
    /// A target that interrupted work must wait for idle before retrying.
    WaitingForIdle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wait {
    /// Both switches are off.
    Off,
    /// Wait for active threads to finish.
    Busy { threads: u32 },
    /// The machine's activity could not be read, which counts as busy.
    ActivityUnknown,
    /// Earliest retry after a failed update.
    BackingOff { until_ms: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Candidates to update now; empty when [Plan::wait] is set or nothing is due.
    pub apply: Vec<Candidate>,
    pub held: Vec<(Candidate, Held)>,
    pub wait: Option<Wait>,
}

/// Children inherit the Home runtime switch, defaulting to off if unreadable. Server policy is local.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Context<'a> {
    /// Threads working here; None = unknown, which counts as busy.
    pub busy_threads: Option<u32>,
    pub role: Option<Role>,
    pub home: Option<&'a HomeView>,
    /// Total activity across Children, or `None` if any reading is missing.
    pub children_busy: Option<u32>,
    /// During the update window each target may interrupt work once. OpenCodex always waits
    /// for idle because restarting it disconnects all threads using it.
    pub interrupt: bool,
}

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
        interrupt,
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
    if interrupt && busy_threads.is_some_and(|threads| threads > 0) {
        let (first, again): (Vec<_>, Vec<_>) =
            std::mem::take(&mut plan.apply).into_iter().partition(|c| {
                c.kind != ItemKind::OpenCodex && !memory.interrupted.contains(&target_key(c))
            });
        if !first.is_empty() {
            plan.apply = first;
            plan.held.extend(backing_off);
            plan.held
                .extend(again.into_iter().map(|c| (c, Held::WaitingForIdle)));
            return plan;
        }
        plan.apply = again;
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

/// Require a known, sufficient Home version for OpenCodex. Only a known older Home delays
/// a server update, up to [MAX_HOME_SERVER_WAIT_MS]. Provider CLIs never wait.
fn home_runs(home: Option<&HomeView>, candidate: &Candidate) -> bool {
    match candidate.kind {
        ItemKind::ProviderCli => true,
        ItemKind::OpenCodex => home
            .and_then(|h| h.opencodex_version.as_deref())
            .is_some_and(|v| version_at_least(v, &candidate.to_version)),
        ItemKind::Server => home.is_none_or(|h| {
            h.server_wait_over
                || h.server_version
                    .as_deref()
                    .is_none_or(|v| version_at_least(v, &candidate.to_version))
        }),
    }
}

fn normalize_version(v: &str) -> &str {
    let trimmed = v.trim();
    let trimmed = trimmed
        .strip_prefix("goat2-")
        .or_else(|| trimmed.strip_prefix("pen "))
        .unwrap_or(trimmed);
    trimmed.strip_prefix('v').unwrap_or(trimmed)
}

#[derive(Debug, PartialEq, Eq)]
enum PreId<'a> {
    Num(u64),
    Alpha(&'a str),
}

impl Ord for PreId<'_> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        match (self, other) {
            (Self::Num(a), Self::Num(b)) => a.cmp(b),
            (Self::Num(_), Self::Alpha(_)) => std::cmp::Ordering::Less,
            (Self::Alpha(_), Self::Num(_)) => std::cmp::Ordering::Greater,
            (Self::Alpha(a), Self::Alpha(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PreId<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

fn parse_semver(raw: &str) -> Option<(u64, u64, u64, Vec<PreId<'_>>)> {
    let clean = normalize_version(raw);
    let clean = clean.split_once('+').map_or(clean, |(before, _)| before);
    let (core, pre) = match clean.split_once('-') {
        Some((core, pre)) if !pre.is_empty() => (core, Some(pre)),
        Some(_) => return None,
        None => (clean, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    let mut pre_ids = Vec::new();
    if let Some(pre) = pre {
        for seg in pre.split('.') {
            if seg.is_empty() {
                return None;
            }
            if seg.bytes().all(|b| b.is_ascii_digit()) {
                pre_ids.push(PreId::Num(seg.parse::<u64>().ok()?));
            } else {
                pre_ids.push(PreId::Alpha(seg));
            }
        }
    }
    Some((major, minor, patch, pre_ids))
}

/// Compare SemVer after removing `goat2-`, `pen ` or `v` prefixes. Invalid input yields `None`.
#[must_use]
pub fn compare_versions(a: &str, b: &str) -> Option<std::cmp::Ordering> {
    let (amaj, amin, apat, apre) = parse_semver(a)?;
    let (bmaj, bmin, bpat, bpre) = parse_semver(b)?;
    let core = (amaj, amin, apat).cmp(&(bmaj, bmin, bpat));
    if core != std::cmp::Ordering::Equal {
        return Some(core);
    }
    Some(match (apre.is_empty(), bpre.is_empty()) {
        (true, true) => std::cmp::Ordering::Equal,
        (true, false) => std::cmp::Ordering::Greater,
        (false, true) => std::cmp::Ordering::Less,
        (false, false) => apre.cmp(&bpre),
    })
}

/// For non-SemVer versions, require equality after normalization.
#[must_use]
pub fn version_at_least(current: &str, target: &str) -> bool {
    if normalize_version(current) == normalize_version(target) {
        return true;
    }
    compare_versions(current, target).is_some_and(|ord| ord != std::cmp::Ordering::Less)
}

/// Double the activation interval on each subsequent failure up to [MAX_BACKOFF_MS].
#[must_use]
pub fn backoff_ms(attempts: u32) -> u64 {
    let doublings = attempts.saturating_sub(1).min(16);
    ACTIVATION_INTERVAL_MS
        .saturating_mul(1u64 << doublings)
        .min(MAX_BACKOFF_MS)
}

/// Clear successes per target. Preserve backoff while other failures remain.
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
    // Forget failures for superseded versions.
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

/// Stop retrying a permanent failure for this version only.
pub fn give_up(memory: &mut Memory, candidate: &Candidate) {
    let attempts = memory.failures.entry(target_key(candidate)).or_insert(0);
    *attempts = (*attempts).max(MAX_ATTEMPTS_PER_TARGET);
}

#[cfg(test)]
#[path = "auto_update/tests.rs"]
mod tests;
