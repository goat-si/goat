//! Deterministic cross-host Hub (Socket #1) failover and failback state machine.
//!
//! 1:1 Rust port of RN `apps/mobile/src/connection/hubFailover.ts`:
//! - Pure and clock-free: callers pass `now_ms` and query `next_deadline_ms(now_ms)`.
//! - Only one machine is ever the active hub (`active_hub_id`), so cascading across standbys
//!   dials one at a time after `HUB_FAILOVER_GRACE_MS` (10 s).
//! - Exponential retry backoff (`10 s ..= 300 s`) per consecutive failure prevents dial loops
//!   when every paired machine is down.
//! - Zero failover while the phone itself is offline (`HubHealth::Paused`).
//! - Clean failback once the preferred hub stays healthy for `HUB_FAILBACK_STABLE_MS` (15 s).
//! - Single-slot failback probing (`60 s ..= 600 s`) yields whenever Socket #2 is serving a
//!   user-demanded direct peer without counting a miss.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::catalog::MAX_HOST_IDENT_BYTES;
use super::events::{GovernorHostState, NetworkConnectivity};
use super::types::{MAX_CATALOG_HOSTS, SupervisorError};

/// The active hub must stay unreachable this long before the next standby is tried (10 s).
pub const HUB_FAILOVER_GRACE_MS: u64 = 10_000;
/// The preferred hub must stay healthy this long before the phone moves back to it (15 s).
pub const HUB_FAILBACK_STABLE_MS: u64 = 15_000;
/// A machine that failed is skipped for this long, doubling per consecutive failure (10 s).
pub const HUB_FAILOVER_RETRY_BASE_MS: u64 = 10_000;
/// Ceiling for standby retry backoff (300 s).
pub const HUB_FAILOVER_RETRY_MAX_MS: u64 = 300_000;
/// While a standby serves, the preferred hub is probed after this long, doubling per miss (60 s).
pub const HUB_FAILBACK_PROBE_BASE_MS: u64 = 60_000;
/// Ceiling for failback probe backoff (600 s).
pub const HUB_FAILBACK_PROBE_MAX_MS: u64 = 600_000;

/// Timing configuration for [`HubFailoverMachine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubFailoverConfig {
    pub grace_ms: u64,
    pub failback_stable_ms: u64,
    pub retry_base_ms: u64,
    pub retry_max_ms: u64,
    pub probe_base_ms: u64,
    pub probe_max_ms: u64,
}

impl Default for HubFailoverConfig {
    fn default() -> Self {
        Self {
            grace_ms: HUB_FAILOVER_GRACE_MS,
            failback_stable_ms: HUB_FAILBACK_STABLE_MS,
            retry_base_ms: HUB_FAILOVER_RETRY_BASE_MS,
            retry_max_ms: HUB_FAILOVER_RETRY_MAX_MS,
            probe_base_ms: HUB_FAILBACK_PROBE_BASE_MS,
            probe_max_ms: HUB_FAILBACK_PROBE_MAX_MS,
        }
    }
}

impl HubFailoverConfig {
    pub fn validate(&self) -> Result<(), SupervisorError> {
        if self.retry_base_ms == 0 {
            return Err(SupervisorError::InvalidInput {
                field: "retry_base_ms".into(),
                reason: "must be >= 1".into(),
            });
        }
        if self.retry_max_ms < self.retry_base_ms {
            return Err(SupervisorError::InvalidInput {
                field: "retry_max_ms".into(),
                reason: "must be >= retry_base_ms".into(),
            });
        }
        if self.probe_base_ms == 0 {
            return Err(SupervisorError::InvalidInput {
                field: "probe_base_ms".into(),
                reason: "must be >= 1".into(),
            });
        }
        if self.probe_max_ms < self.probe_base_ms {
            return Err(SupervisorError::InvalidInput {
                field: "probe_max_ms".into(),
                reason: "must be >= probe_base_ms".into(),
            });
        }
        Ok(())
    }
}

/// Candidate machine eligible to serve as Hub (Socket #1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubCandidate {
    pub environment_id: String,
    /// True for a machine the phone reaches by itself (Pen or direct route), not behind a relay/hub.
    pub desktop_class: bool,
    /// False for a hub-proxy machine that cannot stand in for a down hub; only used if preferred.
    pub standby: bool,
}

/// Normalized health report for one candidate host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HubHealth {
    /// Connected socket.
    Healthy,
    /// Desired and not connected (connecting / backoff / circuit open / failed).
    Down,
    /// Phone itself is offline or background-suspended: no machine is at fault, no grace runs.
    Paused,
    /// Nothing is dialing this machine: no news either way.
    Idle,
}

/// Reason why the phone failed over away from the previous active hub.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HubFailoverReason {
    PreferredUnreachable,
    StandbyUnreachable,
}

/// Snapshot of the cross-host Hub failover state machine.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubFailoverState {
    /// Preferred hub when it is still an eligible candidate.
    pub preferred_hub_id: Option<String>,
    /// Machine currently serving as Hub (Socket #1).
    pub active_hub_id: Option<String>,
    /// True when a standby is standing in for `preferred_hub_id`.
    pub failed_over: bool,
    /// Reason for failover (`Some` iff `failed_over` is true).
    pub failover_reason: Option<HubFailoverReason>,
    /// All other eligible standby candidates in exact failover priority order.
    pub standby_candidates: Vec<String>,
    /// Preferred hub dialed on the free peer slot (Socket #2) to check recovery; at most one.
    pub failback_probe_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FailbackProbe {
    id: String,
    started_at_ms: u64,
}

/// Maps per-host governor state + connectivity to [`HubHealth`].
/// Only a live `Connected` socket is `Healthy`; offline/suspended pauses failover grace.
pub fn hub_health_from_governor(
    state: &GovernorHostState,
    desired: bool,
    connectivity: NetworkConnectivity,
) -> HubHealth {
    if connectivity == NetworkConnectivity::Offline {
        return HubHealth::Paused;
    }
    match state {
        GovernorHostState::Connected { .. } => HubHealth::Healthy,
        GovernorHostState::Suspended { .. } => HubHealth::Paused,
        _ if !desired => HubHealth::Idle,
        _ => HubHealth::Down,
    }
}

/// Order hub candidates deterministically:
/// preferred hub first (even if `standby == false`), then `desktop_class` machines before
/// non-desktop machines, each group ordered by `last_healthy_at_ms` descending (most recent
/// first), then catalog order.
pub fn order_hub_candidates(
    preferred_hub_id: Option<&str>,
    candidates: &[HubCandidate],
    last_healthy_at_ms: &BTreeMap<String, u64>,
) -> Vec<String> {
    let preferred = preferred_hub_id.and_then(|pref| {
        candidates
            .iter()
            .find(|c| c.environment_id == pref)
            .map(|c| c.environment_id.as_str())
    });

    let mut rest: Vec<(usize, &HubCandidate)> = candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| preferred != Some(c.environment_id.as_str()) && c.standby)
        .collect();

    rest.sort_by(|(left_idx, left), (right_idx, right)| {
        right
            .desktop_class
            .cmp(&left.desktop_class)
            .then_with(|| {
                let left_at = last_healthy_at_ms.get(&left.environment_id).copied();
                let right_at = last_healthy_at_ms.get(&right.environment_id).copied();
                match (left_at, right_at) {
                    (Some(l), Some(r)) => r.cmp(&l),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                }
            })
            .then_with(|| left_idx.cmp(right_idx))
    });

    let mut ordered = Vec::with_capacity(rest.len() + usize::from(preferred.is_some()));
    if let Some(pref) = preferred {
        ordered.push(pref.to_owned());
    }
    for (_, cand) in rest {
        ordered.push(cand.environment_id.clone());
    }
    ordered
}

/// Pure, clock-free cross-host Hub failover state machine.
#[derive(Debug)]
pub struct HubFailoverMachine {
    config: HubFailoverConfig,
    requested_preferred_id: Option<String>,
    candidates: Vec<HubCandidate>,
    order: Vec<String>,
    active_id: Option<String>,
    reason: Option<HubFailoverReason>,
    down_since: BTreeMap<String, u64>,
    healthy_since: BTreeMap<String, u64>,
    last_healthy_at: BTreeMap<String, u64>,
    failed_until: BTreeMap<String, u64>,
    consecutive_failures: u32,
    hold_until: Option<u64>,
    probe: Option<FailbackProbe>,
    next_probe_at: Option<u64>,
    probe_misses: u32,
    phone_offline: bool,
    probe_allowed: bool,
    snapshot: HubFailoverState,
}

impl Default for HubFailoverMachine {
    fn default() -> Self {
        Self::new(HubFailoverConfig::default())
    }
}

impl HubFailoverMachine {
    pub fn new(config: HubFailoverConfig) -> Self {
        Self {
            config,
            requested_preferred_id: None,
            candidates: Vec::new(),
            order: Vec::new(),
            active_id: None,
            reason: None,
            down_since: BTreeMap::new(),
            healthy_since: BTreeMap::new(),
            last_healthy_at: BTreeMap::new(),
            failed_until: BTreeMap::new(),
            consecutive_failures: 0,
            hold_until: None,
            probe: None,
            next_probe_at: None,
            probe_misses: 0,
            phone_offline: false,
            probe_allowed: true,
            snapshot: HubFailoverState::default(),
        }
    }

    pub fn config(&self) -> HubFailoverConfig {
        self.config
    }

    pub fn set_config(&mut self, config: HubFailoverConfig) -> Result<(), SupervisorError> {
        config.validate()?;
        self.config = config;
        Ok(())
    }

    pub fn requested_preferred_id(&self) -> Option<&str> {
        self.requested_preferred_id.as_deref()
    }

    pub fn candidates(&self) -> &[HubCandidate] {
        &self.candidates
    }

    pub fn state(&self) -> &HubFailoverState {
        &self.snapshot
    }

    /// Machines whose health failover watches: the active hub and (when failed over) the preferred hub.
    pub fn watched_entry_ids(&self) -> Vec<String> {
        let mut ids = Vec::with_capacity(2);
        if let Some(active) = &self.snapshot.active_hub_id {
            ids.push(active.clone());
        }
        if self.snapshot.failed_over
            && let Some(preferred) = &self.snapshot.preferred_hub_id
            && !ids.iter().any(|id| id == preferred)
        {
            ids.push(preferred.clone());
        }
        ids
    }

    /// Update preferred hub and candidate fleet. Returns `true` when published [`HubFailoverState`] changed.
    /// A new preferred hub restarts selection from it while preserving `healthy_since` / `last_healthy_at`.
    pub fn set_candidates(
        &mut self,
        preferred_hub_id: Option<String>,
        candidates: Vec<HubCandidate>,
        now_ms: u64,
    ) -> Result<bool, SupervisorError> {
        let clean_preferred = normalize_optional_id(preferred_hub_id, "preferred_hub_id")?;
        let clean_candidates = normalize_candidates(candidates)?;
        self.prune_absent(&clean_candidates);
        self.candidates = clean_candidates;

        if clean_preferred != self.requested_preferred_id {
            self.requested_preferred_id = clean_preferred.clone();
            self.reset_all();
            self.active_id = None;
            if let Some(pref) = &clean_preferred
                && self.candidates.iter().any(|c| &c.environment_id == pref)
            {
                self.activate(Some(pref.clone()), now_ms);
            }
        }

        self.evaluate(now_ms);
        Ok(self.publish())
    }

    /// Report connection health for one host. Returns `true` when [`HubFailoverState`] changed.
    pub fn report_health(&mut self, environment_id: &str, health: HubHealth, now_ms: u64) -> bool {
        let trimmed = environment_id.trim();
        if trimmed.is_empty() || trimmed.len() > MAX_HOST_IDENT_BYTES {
            return false;
        }
        let known_candidate = self.candidates.iter().any(|c| c.environment_id == trimmed);
        if !self.candidates.is_empty() && !known_candidate {
            if health == HubHealth::Paused {
                self.phone_offline = true;
                self.down_since.clear();
                self.evaluate(now_ms);
                return self.publish();
            }
            return false;
        }
        if self.candidates.is_empty()
            && !self.healthy_since.contains_key(trimmed)
            && !self.down_since.contains_key(trimmed)
            && !self.last_healthy_at.contains_key(trimmed)
            && self
                .healthy_since
                .len()
                .max(self.down_since.len())
                .max(self.last_healthy_at.len())
                >= MAX_CATALOG_HOSTS
        {
            return false;
        }

        match health {
            HubHealth::Healthy => {
                self.phone_offline = false;
                self.down_since.remove(trimmed);
                self.healthy_since
                    .entry(trimmed.to_owned())
                    .or_insert(now_ms);
                self.last_healthy_at.insert(trimmed.to_owned(), now_ms);
                if self.active_id.as_deref() == Some(trimmed) {
                    self.failed_until.remove(trimmed);
                    self.consecutive_failures = 0;
                    self.hold_until = None;
                }
            }
            HubHealth::Down => {
                self.phone_offline = false;
                self.healthy_since.remove(trimmed);
                self.down_since.entry(trimmed.to_owned()).or_insert(now_ms);
            }
            HubHealth::Paused => {
                self.phone_offline = true;
                self.healthy_since.remove(trimmed);
                self.down_since.clear();
            }
            HubHealth::Idle => {
                self.healthy_since.remove(trimmed);
            }
        }
        self.evaluate(now_ms);
        self.publish()
    }

    /// Advance grace, retry backoff, failback cool-down, and probe timers to `now_ms`.
    pub fn tick(&mut self, now_ms: u64) -> bool {
        self.evaluate(now_ms);
        self.publish()
    }

    /// Network came back: clear per-host failure backoffs and probe misses so every machine gets a fresh chance.
    pub fn reset_failures(&mut self, now_ms: u64) -> bool {
        self.failed_until.clear();
        self.consecutive_failures = 0;
        self.hold_until = None;
        self.probe_misses = 0;
        self.next_probe_at = None;
        self.evaluate(now_ms);
        self.publish()
    }

    /// Set whether Socket #2 (the peer slot) is free for a failback probe.
    /// While `false`, no probe runs and no miss is counted; an overdue probe starts immediately once free.
    pub fn set_probe_allowed(&mut self, allowed: bool, now_ms: u64) -> bool {
        self.probe_allowed = allowed;
        self.evaluate(now_ms);
        self.publish()
    }

    /// Next timestamp strictly after `now_ms` when `tick` can change state, or `None` while settled.
    pub fn next_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        self.deadlines_ms()
            .into_iter()
            .filter(|&d| d > now_ms)
            .min()
    }

    /// Every such time, those that are over included.
    pub(crate) fn deadlines_ms(&self) -> Vec<u64> {
        let mut deadlines = Vec::with_capacity(4);
        if !self.phone_offline
            && let Some(active) = &self.active_id
            && let Some(&since) = self.down_since.get(active)
        {
            let grace_at = since.saturating_add(self.config.grace_ms);
            let effective = self.hold_until.map_or(grace_at, |hold| grace_at.max(hold));
            deadlines.push(effective);
        }
        if !self.phone_offline
            && self.is_failed_over()
            && let Some(preferred) = self.preferred_id()
        {
            if let Some(&healthy_at) = self.healthy_since.get(preferred) {
                deadlines.push(healthy_at.saturating_add(self.config.failback_stable_ms));
            }
            if let Some(probe) = &self.probe {
                deadlines.push(probe.started_at_ms.saturating_add(self.config.grace_ms));
            } else if self.probe_allowed
                && let Some(next_probe) = self.next_probe_at
            {
                deadlines.push(next_probe);
            }
        }
        deadlines
    }

    fn preferred_id(&self) -> Option<&str> {
        let req = self.requested_preferred_id.as_deref()?;
        self.order.iter().any(|id| id == req).then_some(req)
    }

    fn is_failed_over(&self) -> bool {
        match (self.preferred_id(), self.active_id.as_deref()) {
            (Some(preferred), Some(active)) => active != preferred,
            _ => false,
        }
    }

    fn is_failed(&self, environment_id: &str, now_ms: u64) -> bool {
        self.failed_until
            .get(environment_id)
            .is_some_and(|&until| until > now_ms)
    }

    fn clear_probe(&mut self) {
        self.probe = None;
        self.next_probe_at = None;
        self.probe_misses = 0;
    }

    fn reset_all(&mut self) {
        self.down_since.clear();
        self.failed_until.clear();
        self.consecutive_failures = 0;
        self.hold_until = None;
        self.reason = None;
        self.clear_probe();
    }

    fn prune_absent(&mut self, next_candidates: &[HubCandidate]) {
        let present: BTreeSet<&str> = next_candidates
            .iter()
            .map(|c| c.environment_id.as_str())
            .collect();
        self.down_since
            .retain(|id, _| present.contains(id.as_str()));
        self.healthy_since
            .retain(|id, _| present.contains(id.as_str()));
        self.last_healthy_at
            .retain(|id, _| present.contains(id.as_str()));
        self.failed_until
            .retain(|id, _| present.contains(id.as_str()));
        if self
            .probe
            .as_ref()
            .is_some_and(|p| !present.contains(p.id.as_str()))
        {
            self.clear_probe();
        }
    }

    fn activate(&mut self, environment_id: Option<String>, now_ms: u64) {
        self.active_id = environment_id.clone();
        self.hold_until = None;
        if let Some(id) = environment_id {
            if !self.healthy_since.contains_key(&id) && !self.phone_offline {
                self.down_since.insert(id.clone(), now_ms);
            } else {
                self.down_since.remove(&id);
            }
            if self.probe.as_ref().is_some_and(|p| p.id == id) {
                self.probe = None;
            }
        }
    }

    fn next_eligible(&self, now_ms: u64) -> Option<String> {
        let len = self.order.len();
        if len == 0 {
            return None;
        }
        let start = self
            .active_id
            .as_deref()
            .and_then(|active| self.order.iter().position(|id| id == active));
        for step in 1..=len {
            let idx = match start {
                Some(s) => (s + step) % len,
                None => (step - 1) % len,
            };
            let candidate = &self.order[idx];
            if self.active_id.as_deref() != Some(candidate.as_str())
                && !self.is_failed(candidate, now_ms)
            {
                return Some(candidate.clone());
            }
        }
        None
    }

    fn evaluate(&mut self, now_ms: u64) {
        self.order = order_hub_candidates(
            self.requested_preferred_id.as_deref(),
            &self.candidates,
            &self.last_healthy_at,
        );

        if let Some(active) = &self.active_id
            && !self.order.iter().any(|id| id == active)
        {
            let vanished = active.clone();
            self.active_id = None;
            self.down_since.remove(&vanished);
        }

        if self.active_id.is_none() && !self.order.is_empty() {
            let first = self
                .order
                .iter()
                .find(|c| !self.is_failed(c, now_ms))
                .cloned()
                .unwrap_or_else(|| self.order[0].clone());
            self.activate(Some(first), now_ms);
            if self.is_failed_over() && self.reason.is_none() {
                self.reason = Some(HubFailoverReason::StandbyUnreachable);
            }
        }

        // Active hub stayed unreachable past grace: move to the next standby, one at a time.
        if !self.phone_offline
            && let Some(active) = self.active_id.clone()
            && let Some(&since) = self.down_since.get(&active)
            && now_ms.saturating_sub(since) >= self.config.grace_ms
            && self.hold_until.is_none_or(|hold| now_ms >= hold)
        {
            let delay_ms = exp_backoff(
                self.config.retry_base_ms,
                self.config.retry_max_ms,
                self.consecutive_failures,
            );
            if !self.is_failed(&active, now_ms) {
                self.failed_until
                    .insert(active.clone(), now_ms.saturating_add(delay_ms));
                self.consecutive_failures = self.consecutive_failures.saturating_add(1);
            }
            if let Some(next) = self.next_eligible(now_ms) {
                let next_reason = if self.preferred_id() == Some(active.as_str()) {
                    HubFailoverReason::PreferredUnreachable
                } else {
                    HubFailoverReason::StandbyUnreachable
                };
                self.reason = Some(next_reason);
                self.activate(Some(next), now_ms);
            } else {
                let min_other = self
                    .order
                    .iter()
                    .filter(|id| id.as_str() != active.as_str())
                    .map(|id| self.failed_until.get(id).copied().unwrap_or(now_ms))
                    .min();
                self.hold_until =
                    Some(min_other.unwrap_or_else(|| now_ms.saturating_add(delay_ms)));
            }
        }

        // Clean failback once preferred hub has stayed healthy through the cool-down (never while offline/paused).
        if !self.phone_offline
            && let Some(preferred) = self.preferred_id().map(str::to_owned)
            && self.active_id.as_deref() != Some(preferred.as_str())
            && let Some(&healthy_at) = self.healthy_since.get(&preferred)
            && now_ms.saturating_sub(healthy_at) >= self.config.failback_stable_ms
        {
            self.failed_until.remove(&preferred);
            self.consecutive_failures = 0;
            self.reason = None;
            self.clear_probe();
            self.activate(Some(preferred), now_ms);
        }

        if !self.is_failed_over() {
            self.reason = None;
            self.clear_probe();
        } else {
            self.update_probe(now_ms);
        }
    }

    fn update_probe(&mut self, now_ms: u64) {
        let (Some(preferred), Some(active)) = (
            self.preferred_id().map(str::to_owned),
            self.active_id.as_deref(),
        ) else {
            return;
        };

        if !self.probe_allowed {
            // Cut short by a user peer: not a miss, and due immediately once the slot frees.
            if self.probe.is_some() {
                self.probe = None;
                self.next_probe_at = Some(now_ms);
            }
            return;
        }

        if let Some(probe) = &self.probe {
            if !self.healthy_since.contains_key(&probe.id)
                && now_ms.saturating_sub(probe.started_at_ms) >= self.config.grace_ms
            {
                self.probe = None;
                self.probe_misses = self.probe_misses.saturating_add(1);
                let delay = exp_backoff(
                    self.config.probe_base_ms,
                    self.config.probe_max_ms,
                    self.probe_misses,
                );
                self.next_probe_at = Some(now_ms.saturating_add(delay));
            }
            return;
        }

        if self.phone_offline
            || !self.healthy_since.contains_key(active)
            || self.healthy_since.contains_key(&preferred)
        {
            return;
        }

        let target_at = *self
            .next_probe_at
            .get_or_insert_with(|| now_ms.saturating_add(self.config.probe_base_ms));
        if now_ms >= target_at {
            self.probe = Some(FailbackProbe {
                id: preferred,
                started_at_ms: now_ms,
            });
        }
    }

    fn publish(&mut self) -> bool {
        let preferred = self.preferred_id().map(str::to_owned);
        let failed_over = self.is_failed_over();
        let standby_candidates: Vec<String> = self
            .order
            .iter()
            .filter(|id| preferred.as_deref() != Some(id.as_str()))
            .cloned()
            .collect();

        let next = HubFailoverState {
            preferred_hub_id: preferred,
            active_hub_id: self.active_id.clone(),
            failed_over,
            failover_reason: if failed_over { self.reason } else { None },
            standby_candidates,
            failback_probe_id: self.probe.as_ref().map(|p| p.id.clone()),
        };

        if next != self.snapshot {
            self.snapshot = next;
            true
        } else {
            false
        }
    }
}

fn exp_backoff(base_ms: u64, max_ms: u64, exponent: u32) -> u64 {
    let shift = exponent.min(63);
    base_ms.saturating_mul(1u64 << shift).min(max_ms)
}

fn normalize_optional_id(
    raw: Option<String>,
    field: &str,
) -> Result<Option<String>, SupervisorError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.len() > MAX_HOST_IDENT_BYTES {
        return Err(SupervisorError::InvalidInput {
            field: field.into(),
            reason: format!("exceeds {MAX_HOST_IDENT_BYTES} byte limit"),
        });
    }
    Ok(Some(trimmed.to_owned()))
}

fn normalize_candidates(
    candidates: Vec<HubCandidate>,
) -> Result<Vec<HubCandidate>, SupervisorError> {
    if candidates.len() > MAX_CATALOG_HOSTS {
        return Err(SupervisorError::InvalidInput {
            field: "candidates".into(),
            reason: format!("exceeds maximum catalog size of {MAX_CATALOG_HOSTS}"),
        });
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(candidates.len());
    for cand in candidates {
        let id = cand.environment_id.trim();
        if id.is_empty() || id.len() > MAX_HOST_IDENT_BYTES {
            return Err(SupervisorError::InvalidInput {
                field: "candidates.environment_id".into(),
                reason: format!("must be 1..={MAX_HOST_IDENT_BYTES} bytes"),
            });
        }
        if seen.insert(id.to_owned()) {
            out.push(HubCandidate {
                environment_id: id.to_owned(),
                desktop_class: cand.desktop_class,
                standby: cand.standby,
            });
        }
    }
    Ok(out)
}
