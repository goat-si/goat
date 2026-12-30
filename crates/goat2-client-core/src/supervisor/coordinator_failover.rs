//! Cross-host Hub failover & one-hop `fold_machine_interest` integration on [`ConnectionSupervisor`].

use std::collections::BTreeSet;

use super::coordinator::ConnectionSupervisor;
use super::events::{GovernorHostState, NetworkConnectivity, SocketRole, SupervisorEvent};
use super::governor::GovernorEffects;
use super::hub_failover::{
    HubCandidate, HubFailoverConfig, HubFailoverState, HubHealth, hub_health_from_governor,
};
use super::machine_interest::{
    FoldContext, FoldedMachineInterest, FoldedMachineInterestPlan, MachineInterestInput,
    MachineInterestLevel, SocketTarget, SocketTargetReason, fold_machine_interest_levels,
    normalize_interest_input,
};
use super::types::{CatalogHostEntry, HostRole, MachineConnectionKind, RouteKind, SupervisorError};

impl ConnectionSupervisor {
    /// Configure Hub failover timing parameters and enable cross-host failover tracking.
    pub fn configure_hub_failover(
        &mut self,
        config: HubFailoverConfig,
    ) -> Result<(), SupervisorError> {
        self.hub_failover.set_config(config)?;
        self.hub_failover_enabled = true;
        Ok(())
    }

    /// Set the preferred Home Hub and derive eligible candidates from the current host catalog.
    ///
    /// Preserves `healthy_since` / `last_healthy_at` when promoting an already-connected host so
    /// switching preferred hub never triggers a 10 s false failover.
    pub fn set_preferred_hub(
        &mut self,
        preferred_hub_id: Option<String>,
        now_ms: u64,
    ) -> Result<HubFailoverState, SupervisorError> {
        self.observe_time(now_ms);
        self.hub_failover_enabled = true;
        let candidates = self.catalog_hub_candidates();
        self.apply_hub_failover_candidates(preferred_hub_id, candidates, now_ms)
    }

    /// Explicitly configure the preferred Hub and candidate fleet (supporting `desktop_class` and
    /// `standby: false` for hub-proxy targets).
    pub fn set_hub_failover_candidates(
        &mut self,
        preferred_hub_id: Option<String>,
        candidates: Vec<HubCandidate>,
        now_ms: u64,
    ) -> Result<HubFailoverState, SupervisorError> {
        self.observe_time(now_ms);
        self.hub_failover_enabled = true;
        self.hub_candidate_overrides.clear();
        for cand in &candidates {
            let id = cand.environment_id.trim();
            if !id.is_empty() {
                self.hub_candidate_overrides
                    .insert(id.to_owned(), (cand.desktop_class, cand.standby));
            }
        }
        self.apply_hub_failover_candidates(preferred_hub_id, candidates, now_ms)
    }

    /// Explicitly promote a paired standby host to preferred Home Hub ("Set X as Hub").
    ///
    /// Validates that the target exists in the catalog, is enabled, and is not revoked. Preserves
    /// its existing `healthy_since` so an already-connected standby transitions cleanly with zero
    /// failover grace flap.
    pub fn promote_standby_hub(
        &mut self,
        environment_id: &str,
        now_ms: u64,
    ) -> Result<HubFailoverState, SupervisorError> {
        self.observe_time(now_ms);
        let Some(host) = self.catalog.get(environment_id) else {
            return Err(SupervisorError::MachineNotFound {
                environment_id: environment_id.to_owned(),
            });
        };
        if !host.enabled {
            return Err(SupervisorError::InvalidInput {
                field: "environment_id".into(),
                reason: "cannot promote a disabled host to primary hub".into(),
            });
        }
        if self.governor.is_revoked(environment_id) {
            return Err(SupervisorError::InvalidInput {
                field: "environment_id".into(),
                reason: "cannot promote a revoked host to primary hub".into(),
            });
        }
        self.hub_failover_enabled = true;
        let candidates = self.catalog_hub_candidates();
        self.apply_hub_failover_candidates(Some(environment_id.to_owned()), candidates, now_ms)
    }

    /// Report connection health for one host directly into the Hub failover state machine.
    pub fn report_hub_health(
        &mut self,
        environment_id: &str,
        health: HubHealth,
        now_ms: u64,
    ) -> HubFailoverState {
        self.observe_time(now_ms);
        self.hub_failover_enabled = true;
        // An app in the background lets its connections go. Counted as down, the hub would lose its role to another
        // computer as soon as the app opens: the grace would long be over.
        let health = if health == HubHealth::Down && self.governor.is_background_restricted() {
            HubHealth::Paused
        } else {
            health
        };
        self.run_hub_failover_step(|hf| hf.report_health(environment_id, health, now_ms));
        self.hub_failover.state().clone()
    }

    /// Reset all Hub failover failure backoffs and probe misses (e.g. after network recovery).
    pub fn reset_hub_failover_failures(&mut self, now_ms: u64) -> HubFailoverState {
        self.observe_time(now_ms);
        self.hub_failover_enabled = true;
        self.run_hub_failover_step(|hf| hf.reset_failures(now_ms));
        self.hub_failover.state().clone()
    }

    /// Control whether Socket #2 is free to run a failback probe for the preferred Hub.
    pub fn set_hub_failback_probe_allowed(
        &mut self,
        allowed: bool,
        now_ms: u64,
    ) -> HubFailoverState {
        self.observe_time(now_ms);
        self.hub_failover_enabled = true;
        self.run_hub_failover_step(|hf| hf.set_probe_allowed(allowed, now_ms));
        self.hub_failover.state().clone()
    }

    /// Current cross-host Hub failover snapshot.
    pub fn hub_failover_state(&self) -> HubFailoverState {
        self.hub_failover.state().clone()
    }

    /// Earliest timestamp strictly after `now_ms` when Hub failover needs a `tick`, or `None`.
    pub fn hub_failover_next_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        if !self.hub_failover_enabled {
            return None;
        }
        self.hub_failover.next_deadline_ms(now_ms)
    }

    /// Hosts whose connection health Hub failover watches: active hub and (if failed over) preferred hub.
    pub fn hub_failover_watched_ids(&self) -> Vec<String> {
        if !self.hub_failover_enabled {
            return Vec::new();
        }
        self.hub_failover.watched_entry_ids()
    }

    /// Fold active thread/screen/bot/library interests into the exact desired active-socket target
    /// set (`MAX_ACTIVE_MOBILE_SOCKETS = 2`: Home/Standby Hub + `<= 1` ephemeral direct peer or
    /// failback probe) together with deterministic idle/switch-grace/background deadlines and
    /// per-machine `Focus > Visible > Summary` interest levels.
    pub fn fold_machine_interest(
        &mut self,
        input: MachineInterestInput,
        now_ms: u64,
    ) -> Result<FoldedMachineInterestPlan, SupervisorError> {
        self.observe_time(now_ms);
        let normalized = normalize_interest_input(input)?;

        // Advance Hub failover timers up to `now_ms` before resolving Socket #1 and failback probe.
        if self.hub_failover_enabled {
            self.run_hub_failover_step(|hf| hf.tick(now_ms));
        }

        let effective_hidden = normalized.hidden
            || self.governor.is_background_restricted()
            || !self.governor.tab_visible();

        let home_hub_id = self.resolve_effective_home_hub_id();
        let catalog_non_empty = !self.catalog.is_empty();
        let max_active_sockets = self.governor.config.max_active_sockets;

        let decision = {
            let catalog = &self.catalog;
            let governor = &self.governor;
            let is_eligible = |id: &str| -> bool {
                if governor.is_revoked(id) {
                    return false;
                }
                if catalog_non_empty {
                    catalog.get(id).is_some_and(|h| h.enabled)
                } else {
                    !id.is_empty()
                }
            };
            let route_kind_for =
                |id: &str| -> RouteKind { resolve_effective_route_kind(catalog, governor, id) };

            let ctx = FoldContext {
                max_active_sockets,
                home_hub_id: home_hub_id.as_deref(),
                effective_hidden,
                now_ms,
                is_eligible: &is_eligible,
                route_kind_for: &route_kind_for,
            };

            self.interest_folder.fold(&normalized, &ctx)
        };

        // Keep slot governor focus aligned with the folded user focus ONLY when foregrounded and focus
        // actually changed, so repeated folds or background folds never reset `direct_timer` (P1-3).
        if !effective_hidden
            && self.governor.focused_host_id() != decision.focused_environment_id.as_deref()
        {
            self.governor
                .focus_host(decision.focused_environment_id.clone(), now_ms);
        }

        // Coordinate Socket #2 failback probe eligibility: yield peer slot whenever a user peer is active.
        if self.hub_failover_enabled {
            let probe_allowed =
                max_active_sockets >= 2 && !effective_hidden && decision.direct_peer_id.is_none();
            self.run_hub_failover_step(|hf| hf.set_probe_allowed(probe_allowed, now_ms));
        }

        let failover_state = self.hub_failover.state().clone();
        let effective_home = self.resolve_effective_home_hub_id();

        let mut active_targets = Vec::with_capacity(max_active_sockets as usize);
        if let Some(home_id) = &effective_home {
            let reason = if failover_state.failed_over
                && failover_state.active_hub_id.as_deref() == Some(home_id.as_str())
            {
                SocketTargetReason::FailoverStandby
            } else {
                SocketTargetReason::HomeHub
            };
            active_targets.push(SocketTarget {
                environment_id: home_id.clone(),
                role: SocketRole::Home,
                reason,
                release_deadline_ms: None,
                release_reason: None,
            });
        }

        let mut final_direct_peer = decision.direct_peer_id.clone();
        let mut active_failback_probe = None;

        if (active_targets.len() as u32) < max_active_sockets {
            if let Some(peer_id) = &decision.direct_peer_id {
                if effective_home.as_deref() != Some(peer_id.as_str()) {
                    active_targets.push(SocketTarget {
                        environment_id: peer_id.clone(),
                        role: SocketRole::Direct,
                        reason: decision
                            .direct_reason
                            .unwrap_or(SocketTargetReason::FocusedPeer),
                        release_deadline_ms: decision.direct_release_deadline_ms,
                        release_reason: decision.direct_release_reason,
                    });
                } else {
                    final_direct_peer = None;
                }
            } else if !effective_hidden
                && let Some(probe_id) = &failover_state.failback_probe_id
                && effective_home.as_deref() != Some(probe_id.as_str())
                && self.is_host_eligible(probe_id, catalog_non_empty)
            {
                let probe_deadline = self.hub_failover.next_deadline_ms(now_ms);
                active_failback_probe = Some(probe_id.clone());
                final_direct_peer = Some(probe_id.clone());
                active_targets.push(SocketTarget {
                    environment_id: probe_id.clone(),
                    role: SocketRole::Direct,
                    reason: SocketTargetReason::FailbackProbe,
                    release_deadline_ms: probe_deadline,
                    release_reason: None,
                });
            }
        }

        // Fold per-machine wire interest levels (`Focus > Visible > Summary`, `Summary` when hidden).
        let machine_interests = self.compute_machine_interests(
            &normalized.visible_environment_ids,
            effective_home.as_deref(),
            decision.focused_environment_id.as_deref(),
            effective_hidden,
        );

        let failover_deadline = self.hub_failover_next_deadline_ms(now_ms);
        let direct_deadline = decision
            .direct_release_deadline_ms
            .filter(|&deadline| deadline > now_ms);
        let next_deadline_ms = match (direct_deadline, failover_deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };

        Ok(FoldedMachineInterestPlan {
            max_active_sockets,
            home_hub_id: effective_home,
            direct_peer_id: final_direct_peer,
            failback_probe_id: active_failback_probe,
            active_targets,
            evict_environment_ids: decision.evict_environment_ids,
            machine_interests,
            direct_release_deadline_ms: decision.direct_release_deadline_ms,
            direct_release_reason: decision.direct_release_reason,
            next_deadline_ms,
            hub_failover: failover_state,
        })
    }

    pub(crate) fn sync_hub_failover_catalog(&mut self, now_ms: u64) {
        if !self.hub_failover_enabled {
            return;
        }
        let preferred = self
            .hub_failover
            .requested_preferred_id()
            .map(str::to_owned);
        let candidates = self.catalog_hub_candidates();
        let _ = self.apply_hub_failover_candidates(preferred, candidates, now_ms);
    }

    pub(crate) fn sync_hub_failover_host_state(&mut self, environment_id: &str, now_ms: u64) {
        if !self.hub_failover_enabled {
            return;
        }
        let health = if self.governor.is_background_restricted() {
            HubHealth::Paused
        } else {
            let state = self.governor.host_state(environment_id);
            let desired = self
                .governor
                .hosts
                .get(environment_id)
                .is_some_and(|e| e.desired);
            hub_health_from_governor(&state, desired, self.governor.connectivity())
        };
        self.run_hub_failover_step(|hf| hf.report_health(environment_id, health, now_ms));
    }

    pub(crate) fn on_hub_failover_paused(&mut self, now_ms: u64) {
        if !self.hub_failover_enabled {
            return;
        }
        let mut targets = self.hub_failover.watched_entry_ids();
        if targets.is_empty()
            && let Some(req) = self.hub_failover.requested_preferred_id()
        {
            targets.push(req.to_owned());
        }
        for env_id in targets {
            self.run_hub_failover_step(|hf| hf.report_health(&env_id, HubHealth::Paused, now_ms));
        }
    }

    pub(crate) fn on_hub_failover_online(&mut self, now_ms: u64) {
        if !self.hub_failover_enabled {
            return;
        }
        self.run_hub_failover_step(|hf| hf.reset_failures(now_ms));
        self.sync_hub_failover_watched_health(now_ms);
    }

    pub(crate) fn sync_hub_failover_watched_health(&mut self, now_ms: u64) {
        if !self.hub_failover_enabled {
            return;
        }
        let watched = self.hub_failover.watched_entry_ids();
        for env_id in watched {
            self.sync_hub_failover_host_state(&env_id, now_ms);
        }
    }

    pub(crate) fn tick_hub_failover_and_interest(&mut self, now_ms: u64) {
        if let Some((_expired_peer, _reason)) = self.interest_folder.tick(now_ms)
            && self.hub_failover_enabled
        {
            let probe_allowed = self.governor.config.max_active_sockets >= 2
                && !self.governor.is_background_restricted()
                && self.governor.tab_visible();
            self.run_hub_failover_step(|hf| hf.set_probe_allowed(probe_allowed, now_ms));
        }
        if self.hub_failover_enabled {
            self.run_hub_failover_step(|hf| hf.tick(now_ms));
        }
    }

    pub(crate) fn effective_route_kind_for(&self, environment_id: &str) -> RouteKind {
        resolve_effective_route_kind(&self.catalog, &self.governor, environment_id)
    }

    fn is_host_eligible(&self, environment_id: &str, catalog_non_empty: bool) -> bool {
        if self.governor.is_revoked(environment_id) {
            return false;
        }
        if catalog_non_empty {
            self.catalog.get(environment_id).is_some_and(|h| h.enabled)
        } else {
            !environment_id.is_empty()
        }
    }

    fn apply_hub_failover_candidates(
        &mut self,
        preferred_hub_id: Option<String>,
        candidates: Vec<HubCandidate>,
        now_ms: u64,
    ) -> Result<HubFailoverState, SupervisorError> {
        let prev_active = self.hub_failover.state().active_hub_id.clone();
        let paused = self.governor.connectivity() == NetworkConnectivity::Offline
            || self.governor.is_background_restricted();
        let connected_ids: Vec<String> = if paused {
            Vec::new()
        } else {
            candidates
                .iter()
                .filter(|c| {
                    matches!(
                        self.governor.host_state(&c.environment_id),
                        GovernorHostState::Connected { .. }
                    )
                })
                .map(|c| c.environment_id.clone())
                .collect()
        };
        let mut changed = self
            .hub_failover
            .set_candidates(preferred_hub_id, candidates, now_ms)?;
        if paused {
            let watched = self.hub_failover.watched_entry_ids();
            for env_id in watched {
                changed |= self
                    .hub_failover
                    .report_health(&env_id, HubHealth::Paused, now_ms);
            }
        } else {
            for env_id in connected_ids {
                changed |= self
                    .hub_failover
                    .report_health(&env_id, HubHealth::Healthy, now_ms);
            }
        }
        self.finalize_hub_failover_change(prev_active, changed);
        Ok(self.hub_failover.state().clone())
    }

    fn run_hub_failover_step<F>(&mut self, step: F)
    where
        F: FnOnce(&mut super::hub_failover::HubFailoverMachine) -> bool,
    {
        let prev_active = self.hub_failover.state().active_hub_id.clone();
        let changed = step(&mut self.hub_failover);
        self.finalize_hub_failover_change(prev_active, changed);
    }

    fn finalize_hub_failover_change(&mut self, prev_active: Option<String>, changed: bool) {
        if !changed {
            return;
        }
        let next = self.hub_failover.state().clone();
        if next.active_hub_id != prev_active {
            let prev_syncing = self.syncing_hub_failover;
            self.syncing_hub_failover = true;
            let mut effects = GovernorEffects::default();
            self.governor
                .set_home_host(next.active_hub_id.clone(), &mut effects);
            self.absorb_effects(effects);
            // The new Hub may have waited for a slot, and has one now.
            self.ticked_at_ms = None;
            self.syncing_hub_failover = prev_syncing;
            if next.failed_over && next.active_hub_id.is_some() {
                self.failovers_triggered = self.failovers_triggered.saturating_add(1);
            }
        }
        self.events
            .push(SupervisorEvent::HubFailoverChanged { state: next });
    }

    fn catalog_hub_candidates(&self) -> Vec<HubCandidate> {
        self.catalog
            .entries()
            .into_iter()
            .filter(|host| host.enabled && !self.governor.is_revoked(&host.environment_id))
            .map(|host| self.candidate_from_catalog_entry(&host))
            .collect()
    }

    fn candidate_from_catalog_entry(&self, host: &CatalogHostEntry) -> HubCandidate {
        if let Some(&(desktop_class, standby)) =
            self.hub_candidate_overrides.get(&host.environment_id)
        {
            return HubCandidate {
                environment_id: host.environment_id.clone(),
                desktop_class,
                standby,
            };
        }
        HubCandidate {
            environment_id: host.environment_id.clone(),
            desktop_class: host.connection_kind != MachineConnectionKind::CloudRelay,
            standby: true,
        }
    }

    pub(crate) fn resolve_effective_home_hub_id(&self) -> Option<String> {
        if self.hub_failover_enabled
            && let Some(active) = self.hub_failover.state().active_hub_id.clone()
        {
            return Some(active);
        }
        if let Some(home) = self.governor.home_host_id()
            && !self.governor.is_revoked(home)
            && (self.catalog.is_empty()
                || self.catalog.get(home).is_some_and(|entry| entry.enabled))
        {
            return Some(home.to_owned());
        }
        let entries = self.catalog.entries();
        entries
            .iter()
            .find(|h| {
                h.enabled
                    && !self.governor.is_revoked(&h.environment_id)
                    && (h.is_hub || h.role == HostRole::Primary)
            })
            .or_else(|| {
                entries
                    .iter()
                    .find(|h| h.enabled && !self.governor.is_revoked(&h.environment_id))
            })
            .map(|h| h.environment_id.clone())
    }

    fn compute_machine_interests(
        &self,
        visible_ids: &[String],
        home_hub_id: Option<&str>,
        focused_id: Option<&str>,
        effective_hidden: bool,
    ) -> Vec<FoldedMachineInterest> {
        let catalog_non_empty = !self.catalog.is_empty();
        let visible_set: BTreeSet<&str> = visible_ids
            .iter()
            .map(String::as_str)
            .filter(|id| self.is_host_eligible(id, catalog_non_empty))
            .collect();
        let mut all_ids = BTreeSet::new();
        for entry in self.catalog.entries() {
            if entry.enabled && !self.governor.is_revoked(&entry.environment_id) {
                all_ids.insert(entry.environment_id);
            }
        }
        for id in &visible_set {
            all_ids.insert((*id).to_owned());
        }
        if let Some(id) = home_hub_id {
            all_ids.insert(id.to_owned());
        }
        if let Some(id) = focused_id {
            all_ids.insert(id.to_owned());
        }

        let mut out = Vec::with_capacity(all_ids.len());
        for env_id in all_ids {
            let mut holds = Vec::with_capacity(2);
            let is_focused = focused_id == Some(env_id.as_str());
            if is_focused {
                holds.push(MachineInterestLevel::Focus);
            }
            if visible_set.contains(env_id.as_str()) {
                holds.push(MachineInterestLevel::Visible);
            }
            let level = fold_machine_interest_levels(&holds, effective_hidden);
            out.push(FoldedMachineInterest {
                environment_id: env_id,
                level,
                open_machine: !effective_hidden && is_focused,
            });
        }
        out
    }
}

fn resolve_effective_route_kind(
    catalog: &super::catalog::HostCatalog,
    governor: &super::governor::ConnectionGovernor,
    environment_id: &str,
) -> RouteKind {
    if let GovernorHostState::Connected { route_kind, .. } = governor.host_state(environment_id) {
        return route_kind;
    }
    if let Some(host) = catalog.get(environment_id) {
        if let Some(hint) = host.direct_addresses.first() {
            return hint.route_kind;
        }
        return match host.connection_kind {
            MachineConnectionKind::DirectLan => RouteKind::DirectLan,
            MachineConnectionKind::Tailscale => RouteKind::Tailscale,
            MachineConnectionKind::Pen => RouteKind::PenRelay,
            MachineConnectionKind::CloudRelay => RouteKind::CloudRelay,
        };
    }
    RouteKind::PenRelay
}
