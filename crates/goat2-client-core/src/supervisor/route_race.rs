//! Parallel direct-vs-relay route racing, sticky winner hysteresis, fast failover, and 1:1 `socket_id` fencing.

use std::collections::{BTreeMap, BTreeSet};

use super::events::RouteCandidate;
use super::types::{DIRECT_HEAD_START_MS, RouteKind, RoutePreference};

/// Planned leg in a parallel direct-vs-relay route race.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedRaceLeg {
    pub socket_id: String,
    pub candidate: RouteCandidate,
    pub delay_ms: u64,
    pub is_race: bool,
}

/// Outcome of resolving a connected socket inside [`RouteRaceEngine`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RaceWinOutcome {
    /// Socket was stale (not fenced in); caller must drop the event.
    StaleDropped,
    /// Socket was already the active incumbent; confirmation is idempotent and leaves racers intact.
    AlreadyActive { candidate: RouteCandidate },
    /// Socket won and became the active route; losers must be closed.
    Promoted {
        candidate: RouteCandidate,
        loser_socket_ids: Vec<String>,
    },
    /// Socket authenticated but sticky hysteresis kept the incumbent winner; close the newcomer.
    KeptIncumbent { rejected_socket_id: String },
}

/// Sticky route winner metadata for hysteresis decisions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StickyWinner {
    pub route_id: String,
    pub route_kind: RouteKind,
    pub won_at_ms: u64,
    pub rtt_ms: Option<u64>,
}

#[derive(Debug, Default)]
struct ActiveSocketFence {
    active_socket_id: Option<String>,
    active_candidate: Option<RouteCandidate>,
    racing_sockets: BTreeMap<String, RouteCandidate>,
}

impl ActiveSocketFence {
    fn is_fenced_in(&self, socket_id: &str) -> bool {
        self.active_socket_id.as_deref() == Some(socket_id)
            || self.racing_sockets.contains_key(socket_id)
    }

    fn is_active(&self, socket_id: &str) -> bool {
        self.active_socket_id.as_deref() == Some(socket_id)
    }

    fn clear_all(&mut self) -> Vec<String> {
        let mut closed = Vec::new();
        if let Some(active) = self.active_socket_id.take() {
            closed.push(active);
        }
        self.active_candidate = None;
        closed.extend(self.racing_sockets.keys().cloned());
        self.racing_sockets.clear();
        closed
    }
}

#[derive(Debug, Default)]
struct HostRouteState {
    fence: ActiveSocketFence,
    /// The active socket is under a check after a wake or a path change: nothing protects it.
    suspect: bool,
    sticky: Option<StickyWinner>,
    cooldowns: BTreeMap<String, u64>,
    refused_routes: BTreeSet<String>,
    /// Persistent route pool (merged across connect & catalog sync) preserved for fast failover.
    route_pool: BTreeMap<String, RouteCandidate>,
    /// Whether the route pool currently reflects catalog-derived candidates only.
    catalog_derived: bool,
}

/// Parallel direct vs Pen relay route racing engine with sticky winner hysteresis and `socket_id` fencing.
#[derive(Debug)]
pub struct RouteRaceEngine {
    hosts: BTreeMap<String, HostRouteState>,
    next_socket_seq: u64,
    sticky_hysteresis_ms: u64,
    hysteresis_rtt_margin_ms: u64,
    better_route_cooldown_ms: u64,
}

impl RouteRaceEngine {
    pub fn new(
        sticky_hysteresis_ms: u64,
        hysteresis_rtt_margin_ms: u64,
        better_route_cooldown_ms: u64,
    ) -> Self {
        Self {
            hosts: BTreeMap::new(),
            next_socket_seq: 0,
            sticky_hysteresis_ms,
            hysteresis_rtt_margin_ms,
            better_route_cooldown_ms,
        }
    }

    fn allocate_socket_id(&mut self, environment_id: &str) -> String {
        self.next_socket_seq = self.next_socket_seq.saturating_add(1);
        format!("sock-{environment_id}-{}", self.next_socket_seq)
    }

    pub fn is_socket_fenced_in(&self, environment_id: &str, socket_id: &str) -> bool {
        self.hosts
            .get(environment_id)
            .is_some_and(|host| host.fence.is_fenced_in(socket_id))
    }

    pub fn is_active_socket(&self, environment_id: &str, socket_id: &str) -> bool {
        self.hosts
            .get(environment_id)
            .is_some_and(|host| host.fence.is_active(socket_id))
    }

    pub fn active_socket_id(&self, environment_id: &str) -> Option<&str> {
        self.hosts
            .get(environment_id)
            .and_then(|host| host.fence.active_socket_id.as_deref())
    }

    /// When the routes of a host that are on cooldown may be dialed again.
    pub(crate) fn cooldown_ends(&self, environment_id: &str) -> impl Iterator<Item = u64> + '_ {
        self.hosts
            .get(environment_id)
            .into_iter()
            .flat_map(|host| host.cooldowns.values().copied())
    }

    pub fn has_racing_sockets(&self, environment_id: &str) -> bool {
        self.hosts
            .get(environment_id)
            .is_some_and(|host| !host.fence.racing_sockets.is_empty())
    }

    pub fn sticky_winner(&self, environment_id: &str) -> Option<&StickyWinner> {
        self.hosts
            .get(environment_id)
            .and_then(|host| host.sticky.as_ref())
    }

    /// Merge caller-supplied candidates into the host's route pool (preserving existing failover routes
    /// when a direct-only upgrade probe runs while connected).
    pub fn register_candidates(
        &mut self,
        environment_id: &str,
        candidates: Vec<RouteCandidate>,
        replace_pool: bool,
        catalog_derived: bool,
    ) {
        let host = self.hosts.entry(environment_id.to_owned()).or_default();
        if replace_pool {
            host.route_pool.clear();
            host.catalog_derived = catalog_derived;
        }
        for candidate in candidates {
            host.route_pool
                .insert(candidate.route_id.clone(), candidate);
        }
    }

    /// Synchronize catalog-derived direct/relay routes so deleted direct IPs are purged immediately.
    pub fn sync_catalog_candidates(
        &mut self,
        environment_id: &str,
        catalog_candidates: Vec<RouteCandidate>,
    ) {
        let Some(host) = self.hosts.get_mut(environment_id) else {
            return;
        };
        let keep_ids: BTreeSet<String> = catalog_candidates
            .iter()
            .map(|c| c.route_id.clone())
            .collect();
        // Remove obsolete catalog-derived `direct:*` / `relay:*` routes that disappeared from the catalog.
        host.route_pool.retain(|id, _| {
            if host.catalog_derived || id.starts_with("direct:") || id.starts_with("relay:") {
                keep_ids.contains(id)
            } else {
                true
            }
        });
        for c in catalog_candidates {
            host.route_pool.insert(c.route_id.clone(), c);
        }
    }

    /// Remove and return any pending racing sockets whose routes were deleted from `route_pool`
    /// or are no longer permitted by `preference`.
    pub fn prune_disallowed_racing_sockets(
        &mut self,
        environment_id: &str,
        preference: RoutePreference,
    ) -> Vec<String> {
        let Some(host) = self.hosts.get_mut(environment_id) else {
            return Vec::new();
        };
        let pruned: Vec<String> = host
            .fence
            .racing_sockets
            .iter()
            .filter(|(_, cand)| {
                !preference_allows(preference, cand.route_kind)
                    || !host.route_pool.contains_key(&cand.route_id)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in &pruned {
            host.fence.racing_sockets.remove(id);
        }
        pruned
    }

    /// Return the candidate associated with a currently fenced-in socket (active or racing).
    pub fn candidate_for_socket(
        &self,
        environment_id: &str,
        socket_id: &str,
    ) -> Option<&RouteCandidate> {
        let host = self.hosts.get(environment_id)?;
        if host.fence.active_socket_id.as_deref() == Some(socket_id) {
            return host.fence.active_candidate.as_ref();
        }
        host.fence.racing_sockets.get(socket_id)
    }

    /// Whether a candidate is still in the host's route pool and permitted by `preference`.
    pub fn is_candidate_allowed(
        &self,
        environment_id: &str,
        candidate: &RouteCandidate,
        preference: RoutePreference,
    ) -> bool {
        if !preference_allows(preference, candidate.route_kind) {
            return false;
        }
        self.hosts
            .get(environment_id)
            .is_some_and(|host| host.route_pool.contains_key(&candidate.route_id))
    }

    pub fn mark_route_refused(&mut self, environment_id: &str, route_id: &str) {
        let host = self.hosts.entry(environment_id.to_owned()).or_default();
        host.refused_routes.insert(route_id.to_owned());
    }

    pub fn clear_host(&mut self, environment_id: &str) -> Vec<String> {
        self.hosts
            .remove(environment_id)
            .map(|mut host| host.fence.clear_all())
            .unwrap_or_default()
    }

    pub fn clear_racing_sockets(&mut self, environment_id: &str) -> Vec<String> {
        let Some(host) = self.hosts.get_mut(environment_id) else {
            return Vec::new();
        };
        let ids: Vec<String> = host.fence.racing_sockets.keys().cloned().collect();
        host.fence.racing_sockets.clear();
        ids
    }

    pub fn reset_cooldowns_on_network_change(&mut self) {
        for host in self.hosts.values_mut() {
            host.cooldowns.clear();
        }
    }

    /// Build a parallel route race plan (best direct path + best relay path) and fence their socket IDs.
    ///
    /// When `probe_candidates` is non-empty while an active socket already exists, only those probe
    /// candidates are raced (while preserving the full `route_pool` for future fast failover!).
    pub fn plan_race(
        &mut self,
        environment_id: &str,
        probe_candidates: Vec<RouteCandidate>,
        preference: RoutePreference,
        now_ms: u64,
        allow_extra_racer: bool,
    ) -> (Vec<PlannedRaceLeg>, Vec<String>) {
        let (selected, replaced_racers, has_active) = {
            let host = self.hosts.entry(environment_id.to_owned()).or_default();
            let has_active = host.fence.active_socket_id.is_some();

            let pool: Vec<RouteCandidate> = if !probe_candidates.is_empty() {
                probe_candidates.clone()
            } else {
                host.route_pool.values().cloned().collect()
            };
            let mut chosen = select_parallel_legs(&pool, host, preference, now_ms);
            if has_active {
                if !allow_extra_racer {
                    chosen.clear();
                } else {
                    chosen.truncate(1);
                }
            } else if !allow_extra_racer {
                chosen.truncate(1);
            }
            // Preserve eligible in-flight sockets when no replacement candidate is permitted!
            if chosen.is_empty() {
                return (Vec::new(), Vec::new());
            }
            if !probe_candidates.is_empty() {
                for c in &probe_candidates {
                    host.route_pool.insert(c.route_id.clone(), c.clone());
                }
            }
            let replaced: Vec<String> = host.fence.racing_sockets.keys().cloned().collect();
            host.fence.racing_sockets.clear();
            (chosen, replaced, has_active)
        };

        let mut planned = Vec::with_capacity(selected.len());
        let multiple = selected.len() > 1;
        for (idx, candidate) in selected.into_iter().enumerate() {
            let socket_id = self.allocate_socket_id(environment_id);
            let delay_ms = if multiple && idx > 0 && !candidate.route_kind.is_direct() {
                DIRECT_HEAD_START_MS
            } else {
                0
            };
            let host = self.hosts.entry(environment_id.to_owned()).or_default();
            host.fence
                .racing_sockets
                .insert(socket_id.clone(), candidate.clone());
            planned.push(PlannedRaceLeg {
                socket_id,
                candidate,
                delay_ms,
                is_race: has_active || idx > 0,
            });
        }
        (planned, replaced_racers)
    }

    /// Resolve a socket that completed authentication/handshake.
    pub fn resolve_socket_connected(
        &mut self,
        environment_id: &str,
        socket_id: &str,
        measured_rtt_ms: Option<u64>,
        now_ms: u64,
    ) -> RaceWinOutcome {
        let Some(host) = self.hosts.get_mut(environment_id) else {
            return RaceWinOutcome::StaleDropped;
        };
        if !host.fence.is_fenced_in(socket_id) {
            return RaceWinOutcome::StaleDropped;
        }
        if host.fence.is_active(socket_id) {
            let Some(candidate) = host.fence.active_candidate.clone() else {
                return RaceWinOutcome::StaleDropped;
            };
            if let Some(sticky) = &mut host.sticky
                && sticky.route_id == candidate.route_id
                && measured_rtt_ms.is_some()
            {
                sticky.rtt_ms = measured_rtt_ms;
            }
            return RaceWinOutcome::AlreadyActive { candidate };
        }

        let Some(candidate) = host.fence.racing_sockets.remove(socket_id) else {
            return RaceWinOutcome::StaleDropped;
        };

        if host.fence.active_socket_id.is_some()
            && !host.suspect
            && !should_replace_sticky(
                host.sticky.as_ref(),
                &candidate,
                measured_rtt_ms,
                now_ms,
                self.sticky_hysteresis_ms,
                self.hysteresis_rtt_margin_ms,
            )
        {
            return RaceWinOutcome::KeptIncumbent {
                rejected_socket_id: socket_id.to_owned(),
            };
        }

        let mut losers: Vec<String> = host.fence.racing_sockets.keys().cloned().collect();
        host.fence.racing_sockets.clear();
        if let Some(prev_active) = host.fence.active_socket_id.take()
            && prev_active != socket_id
        {
            losers.push(prev_active);
        }

        host.fence.active_socket_id = Some(socket_id.to_owned());
        host.fence.active_candidate = Some(candidate.clone());
        host.sticky = Some(StickyWinner {
            route_id: candidate.route_id.clone(),
            route_kind: candidate.route_kind,
            won_at_ms: now_ms,
            rtt_ms: measured_rtt_ms.or(candidate.rtt_estimate_ms),
        });

        RaceWinOutcome::Promoted {
            candidate,
            loser_socket_ids: losers,
        }
    }

    /// Remove a closed/failed socket from the fence.
    pub fn on_socket_terminated(
        &mut self,
        environment_id: &str,
        socket_id: &str,
        now_ms: u64,
    ) -> Option<(bool, Option<String>)> {
        let host = self.hosts.get_mut(environment_id)?;
        if host.fence.is_active(socket_id) {
            host.fence.active_socket_id = None;
            let failed_route = host.fence.active_candidate.take().map(|c| c.route_id);
            host.sticky = None;
            return Some((true, failed_route));
        }
        if let Some(candidate) = host.fence.racing_sockets.remove(socket_id) {
            if host.fence.active_socket_id.is_some() && !host.suspect {
                host.cooldowns.insert(
                    candidate.route_id.clone(),
                    now_ms.saturating_add(self.better_route_cooldown_ms),
                );
            }
            return Some((false, Some(candidate.route_id)));
        }
        None
    }

    /// Select an immediate fast-failover route after the active socket dropped.
    pub fn plan_fast_failover(
        &mut self,
        environment_id: &str,
        failed_route_id: Option<&str>,
        preference: RoutePreference,
        now_ms: u64,
    ) -> Option<PlannedRaceLeg> {
        let candidate = {
            let host = self.hosts.get(environment_id)?;
            let pool: Vec<RouteCandidate> = host.route_pool.values().cloned().collect();
            let mut eligible = filter_and_sort_candidates(&pool, host, preference, now_ms);
            if let Some(failed) = failed_route_id {
                eligible.retain(|c| c.route_id != failed);
            }
            eligible.into_iter().next()?
        };
        let socket_id = self.allocate_socket_id(environment_id);
        let host = self.hosts.entry(environment_id.to_owned()).or_default();
        host.fence
            .racing_sockets
            .insert(socket_id.clone(), candidate.clone());
        Some(PlannedRaceLeg {
            socket_id,
            candidate,
            delay_ms: 0,
            is_race: false,
        })
    }

    pub(crate) fn set_suspect(&mut self, environment_id: &str, suspect: bool) {
        if let Some(host) = self.hosts.get_mut(environment_id) {
            host.suspect = suspect;
        }
    }

    /// The dial that may replace the active socket: the relay route if there is one, because its dial races the direct
    /// addresses too, else the best direct route. The current route counts as well: a new socket on it can work.
    pub(crate) fn plan_replacement(
        &mut self,
        environment_id: &str,
        preference: RoutePreference,
        now_ms: u64,
    ) -> Option<PlannedRaceLeg> {
        let candidate = {
            let host = self.hosts.get(environment_id)?;
            let pool: Vec<RouteCandidate> = host.route_pool.values().cloned().collect();
            let eligible = filter_and_sort_candidates(&pool, host, preference, now_ms);
            eligible
                .iter()
                .find(|c| !c.route_kind.is_direct())
                .or_else(|| eligible.first())
                .cloned()?
        };
        let socket_id = self.allocate_socket_id(environment_id);
        let host = self.hosts.get_mut(environment_id)?;
        host.fence
            .racing_sockets
            .insert(socket_id.clone(), candidate.clone());
        Some(PlannedRaceLeg {
            socket_id,
            candidate,
            delay_ms: 0,
            is_race: true,
        })
    }

    /// Takes one dial out of the race without a cooldown for its route.
    pub(crate) fn withdraw_racing_socket(&mut self, environment_id: &str, socket_id: &str) -> bool {
        self.hosts
            .get_mut(environment_id)
            .is_some_and(|host| host.fence.racing_sockets.remove(socket_id).is_some())
    }

    /// Hosts with a dial on its way.
    pub(crate) fn racing_hosts(&self) -> BTreeSet<String> {
        self.hosts
            .iter()
            .filter(|(_, host)| !host.fence.racing_sockets.is_empty())
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Close all sockets fenced for `environment_id` and clear sticky winner.
    pub fn clear_sockets(&mut self, environment_id: &str) -> Vec<String> {
        let Some(host) = self.hosts.get_mut(environment_id) else {
            return Vec::new();
        };
        host.sticky = None;
        host.fence.clear_all()
    }
}

fn filter_and_sort_candidates(
    candidates: &[RouteCandidate],
    host: &HostRouteState,
    preference: RoutePreference,
    now_ms: u64,
) -> Vec<RouteCandidate> {
    let mut eligible: Vec<RouteCandidate> = candidates
        .iter()
        .filter(|c| !host.refused_routes.contains(&c.route_id))
        .filter(|c| {
            host.cooldowns
                .get(&c.route_id)
                .is_none_or(|&until| until <= now_ms)
        })
        .filter(|c| preference_allows(preference, c.route_kind))
        .cloned()
        .collect();

    eligible.sort_by(|a, b| {
        preference_rank(a.route_kind, preference)
            .cmp(&preference_rank(b.route_kind, preference))
            .then_with(|| {
                a.rtt_estimate_ms
                    .unwrap_or(u64::MAX)
                    .cmp(&b.rtt_estimate_ms.unwrap_or(u64::MAX))
            })
            .then_with(|| a.route_id.cmp(&b.route_id))
    });
    eligible
}

fn select_parallel_legs(
    candidates: &[RouteCandidate],
    host: &HostRouteState,
    preference: RoutePreference,
    now_ms: u64,
) -> Vec<RouteCandidate> {
    let eligible = filter_and_sort_candidates(candidates, host, preference, now_ms);
    if eligible.is_empty() {
        return Vec::new();
    }
    let best_direct = eligible.iter().find(|c| c.route_kind.is_direct()).cloned();
    let best_relay = eligible.iter().find(|c| !c.route_kind.is_direct()).cloned();

    match (preference, best_direct, best_relay) {
        (RoutePreference::PreferRelay, Some(direct), Some(relay)) => vec![relay, direct],
        (_, Some(direct), Some(relay)) => vec![direct, relay],
        (_, Some(direct), None) => vec![direct],
        (_, None, Some(relay)) => vec![relay],
        (_, None, None) => Vec::new(),
    }
}

fn preference_allows(preference: RoutePreference, kind: RouteKind) -> bool {
    match preference {
        RoutePreference::DirectOnly => kind.is_direct(),
        RoutePreference::RelayOnly => !kind.is_direct(),
        RoutePreference::Auto | RoutePreference::PreferDirect | RoutePreference::PreferRelay => {
            true
        }
    }
}

fn preference_rank(kind: RouteKind, preference: RoutePreference) -> u8 {
    match preference {
        RoutePreference::PreferRelay => {
            if kind.is_direct() {
                kind.rank().saturating_add(10)
            } else {
                kind.rank()
            }
        }
        _ => kind.rank(),
    }
}

fn should_replace_sticky(
    sticky: Option<&StickyWinner>,
    candidate: &RouteCandidate,
    candidate_rtt_ms: Option<u64>,
    now_ms: u64,
    hysteresis_ms: u64,
    rtt_margin_ms: u64,
) -> bool {
    let Some(winner) = sticky else {
        return true;
    };
    if winner.route_id == candidate.route_id {
        return false;
    }
    if now_ms.saturating_sub(winner.won_at_ms) < hysteresis_ms {
        return false;
    }
    let cand_rank = candidate.route_kind.rank();
    let win_rank = winner.route_kind.rank();
    if cand_rank < win_rank {
        return true;
    }
    if cand_rank == win_rank
        && let (Some(cand_rtt), Some(win_rtt)) = (
            candidate_rtt_ms.or(candidate.rtt_estimate_ms),
            winner.rtt_ms,
        )
    {
        return cand_rtt.saturating_add(rtt_margin_ms) <= win_rtt;
    }
    false
}
