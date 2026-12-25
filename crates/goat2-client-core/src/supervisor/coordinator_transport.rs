//! Transport, parallel route racing, fast failover, catalog reconciliation, centralized socket
//! cancellation, and 1:1 `socket_id` fencing methods on [`ConnectionSupervisor`].

use std::collections::BTreeSet;

use super::coordinator::{
    ConnectionSupervisor, candidates_from_catalog, validate_route_candidates,
};
use super::events::{
    RouteCandidate, SocketEventDisposition, SocketEvictionReason, SocketRole, SupervisorCommand,
    SupervisorEvent,
};
use super::governor::{DialReservation, GovernorEffects};
use super::route_race::{PlannedRaceLeg, RaceWinOutcome};
use super::types::{CatalogHostEntry, PEN_OVER_CAP_CLOSE_CODE, RoutePreference, SupervisorError};

impl ConnectionSupervisor {
    /// Request connection to `environment_id` using supplied or catalog-derived route candidates.
    pub fn request_connect(
        &mut self,
        environment_id: &str,
        candidates: Vec<RouteCandidate>,
        now_ms: u64,
    ) -> Result<Vec<String>, SupervisorError> {
        self.ticked_at_ms = None;
        self.observe_time(now_ms);
        let Some(host) = self.catalog.get(environment_id).cloned() else {
            return Err(SupervisorError::MachineNotFound {
                environment_id: environment_id.to_owned(),
            });
        };
        if !host.enabled {
            return Err(SupervisorError::InvalidInput {
                field: "environment_id".into(),
                reason: "host is disabled".into(),
            });
        }
        validate_route_candidates(&candidates)?;
        let is_explicit = !candidates.is_empty();
        let resolved = if is_explicit {
            candidates
        } else {
            candidates_from_catalog(&host)
        };
        if resolved.is_empty() {
            return Err(SupervisorError::InvalidInput {
                field: "candidates".into(),
                reason: "no route candidates available".into(),
            });
        }

        let has_in_flight = self.router.active_socket_id(environment_id).is_some()
            || self.router.has_racing_sockets(environment_id);
        if !has_in_flight {
            self.router
                .register_candidates(environment_id, resolved.clone(), true, !is_explicit);
        }

        let mut effects = GovernorEffects::default();
        let can_dial = self
            .governor
            .mark_connect_desired(environment_id, now_ms, &mut effects);
        self.absorb_effects(effects);

        if !can_dial {
            self.sync_hub_failover_host_state(environment_id, now_ms);
            return Ok(Vec::new());
        }
        let ids = self.launch_race_for_host(environment_id, resolved, now_ms)?;
        self.sync_hub_failover_host_state(environment_id, now_ms);
        Ok(ids)
    }

    /// Explicitly disconnect `environment_id` and cancel/close all fenced sockets.
    pub fn request_disconnect(&mut self, environment_id: &str) -> Result<(), SupervisorError> {
        self.ticked_at_ms = None;
        if self.catalog.get(environment_id).is_none() {
            return Err(SupervisorError::MachineNotFound {
                environment_id: environment_id.to_owned(),
            });
        }
        let mut effects = GovernorEffects::default();
        for socket_id in self.router.clear_sockets(environment_id) {
            effects.commands.push(SupervisorCommand::CloseSocket {
                environment_id: environment_id.to_owned(),
                socket_id,
                reason: SocketEvictionReason::Replaced,
            });
        }
        self.governor
            .on_disconnect_requested(environment_id, &mut effects);
        self.absorb_effects(effects);
        self.sync_hub_failover_host_state(environment_id, self.last_now_ms);
        Ok(())
    }

    /// Mark a host revoked, canceling/closing all sockets and forbidding future automatic redials.
    pub fn revoke_host(&mut self, environment_id: &str) -> Result<(), SupervisorError> {
        self.ticked_at_ms = None;
        if self.catalog.get(environment_id).is_none() {
            return Err(SupervisorError::MachineNotFound {
                environment_id: environment_id.to_owned(),
            });
        }
        let mut effects = GovernorEffects::default();
        for socket_id in self.router.clear_sockets(environment_id) {
            effects.commands.push(SupervisorCommand::CloseSocket {
                environment_id: environment_id.to_owned(),
                socket_id,
                reason: SocketEvictionReason::Revoked,
            });
        }
        self.governor.on_host_revoked(environment_id, &mut effects);
        self.absorb_effects(effects);
        self.interest_folder.on_host_removed(environment_id);
        self.sync_hub_failover_catalog(self.last_now_ms);
        Ok(())
    }

    /// Report that `socket_id` authenticated and became ready; resolves race winners and hysteresis.
    pub fn on_socket_connected(
        &mut self,
        environment_id: &str,
        socket_id: &str,
        measured_rtt_ms: Option<u64>,
        now_ms: u64,
    ) -> SocketEventDisposition {
        self.ticked_at_ms = None;
        self.observe_time(now_ms);
        self.router
            .set_suspect(environment_id, self.governor.is_suspect(environment_id));
        let host = self.catalog.get(environment_id).cloned();
        let host_enabled = host.as_ref().is_some_and(|h| h.enabled);
        let route_allowed = host.as_ref().is_some_and(|h| {
            self.router
                .candidate_for_socket(environment_id, socket_id)
                .is_some_and(|cand| {
                    self.router
                        .is_candidate_allowed(environment_id, cand, h.route_preference)
                })
        });

        // Recognize an already-active incumbent before new-dial gating (4430 / background / offline)
        // so duplicate connected notifications stay idempotent and never tear down a live session.
        if host_enabled && route_allowed && self.router.is_active_socket(environment_id, socket_id)
        {
            let _ = self.router.resolve_socket_connected(
                environment_id,
                socket_id,
                measured_rtt_ms,
                now_ms,
            );
            return SocketEventDisposition::Applied;
        }

        // Reject promotion if host was disabled, route disallowed, or governor forbids dialing.
        if !host_enabled
            || !route_allowed
            || !self.governor.is_dial_permitted(environment_id, now_ms)
        {
            if self
                .router
                .on_socket_terminated(environment_id, socket_id, now_ms)
                .is_some()
            {
                self.release_governor_socket(environment_id, socket_id);
                self.cancel_or_close_socket(
                    environment_id,
                    socket_id,
                    SocketEvictionReason::Replaced,
                );
                // If this was the last pending socket for the host, transition out of Connecting.
                if self.router.active_socket_id(environment_id).is_none()
                    && !self.router.has_racing_sockets(environment_id)
                {
                    let mut effects = GovernorEffects::default();
                    if !host_enabled {
                        self.governor
                            .on_disconnect_requested(environment_id, &mut effects);
                    } else {
                        self.governor.on_rejected_last_handshake(
                            environment_id,
                            now_ms,
                            &mut effects,
                        );
                    }
                    self.absorb_effects(effects);
                }
                return SocketEventDisposition::Applied;
            }
            self.stale_socket_events_dropped = self.stale_socket_events_dropped.saturating_add(1);
            return SocketEventDisposition::StaleDropped;
        }

        match self.router.resolve_socket_connected(
            environment_id,
            socket_id,
            measured_rtt_ms,
            now_ms,
        ) {
            RaceWinOutcome::StaleDropped => {
                self.stale_socket_events_dropped =
                    self.stale_socket_events_dropped.saturating_add(1);
                SocketEventDisposition::StaleDropped
            }
            RaceWinOutcome::KeptIncumbent { rejected_socket_id } => {
                self.release_governor_socket(environment_id, &rejected_socket_id);
                self.cancel_or_close_socket(
                    environment_id,
                    &rejected_socket_id,
                    SocketEvictionReason::RaceLost,
                );
                SocketEventDisposition::Applied
            }
            RaceWinOutcome::AlreadyActive { .. } => {
                // Idempotent confirmation for an already-active incumbent; leave active racers untouched.
                SocketEventDisposition::Applied
            }
            RaceWinOutcome::Promoted {
                candidate,
                loser_socket_ids,
            } => {
                for loser in loser_socket_ids {
                    self.release_governor_socket(environment_id, &loser);
                    self.cancel_or_close_socket(
                        environment_id,
                        &loser,
                        SocketEvictionReason::RaceLost,
                    );
                }
                let mut effects = GovernorEffects::default();
                self.governor.on_connected(
                    environment_id,
                    socket_id,
                    &candidate.route_id,
                    candidate.route_kind,
                    now_ms,
                    &mut effects,
                );
                if let Some(rtt_ms) = measured_rtt_ms {
                    self.governor.record_rtt(environment_id, rtt_ms, now_ms);
                }
                self.absorb_effects(effects);
                self.events.push(SupervisorEvent::RouteWinnerSelected {
                    environment_id: environment_id.to_owned(),
                    socket_id: socket_id.to_owned(),
                    route_id: candidate.route_id,
                    route_kind: candidate.route_kind,
                    rtt_ms: measured_rtt_ms.or(candidate.rtt_estimate_ms),
                });
                SocketEventDisposition::Applied
            }
        }
    }

    /// Record inbound/outbound activity on `socket_id` (OPT-4 keepalive piggyback + idle reset).
    pub fn on_socket_activity(
        &mut self,
        environment_id: &str,
        socket_id: &str,
        now_ms: u64,
    ) -> SocketEventDisposition {
        self.observe_time(now_ms);
        if !self.router.is_active_socket(environment_id, socket_id) {
            self.stale_socket_events_dropped = self.stale_socket_events_dropped.saturating_add(1);
            return SocketEventDisposition::StaleDropped;
        }
        self.governor.on_activity(environment_id, socket_id, now_ms);
        let route_kind = self.effective_route_kind_for(environment_id);
        self.interest_folder
            .on_direct_activity(environment_id, route_kind, now_ms);
        SocketEventDisposition::Applied
    }

    /// Report that `socket_id` closed or failed with optional WebSocket close code.
    pub fn on_socket_closed(
        &mut self,
        environment_id: &str,
        socket_id: &str,
        close_code: Option<u16>,
        reason: String,
        now_ms: u64,
    ) -> SocketEventDisposition {
        self.ticked_at_ms = None;
        self.observe_time(now_ms);
        let suspect = self.governor.is_suspect(environment_id);
        self.router.set_suspect(environment_id, suspect);
        let Some((was_active, failed_route_id)) =
            self.router
                .on_socket_terminated(environment_id, socket_id, now_ms)
        else {
            self.stale_socket_events_dropped = self.stale_socket_events_dropped.saturating_add(1);
            return SocketEventDisposition::StaleDropped;
        };

        // Always record a 4430 over-cap floor BEFORE any early return for a racing leg.
        if close_code == Some(PEN_OVER_CAP_CLOSE_CODE) {
            self.governor.record_over_cap(environment_id, now_ms);
        }

        if !was_active {
            self.release_governor_socket(environment_id, socket_id);
            if self.router.active_socket_id(environment_id).is_some()
                || self.router.has_racing_sockets(environment_id)
            {
                if suspect {
                    self.on_racer_failed(environment_id, socket_id, close_code, now_ms);
                }
                return SocketEventDisposition::Applied;
            }
        } else if suspect && self.hand_over_to_racer(environment_id, socket_id, now_ms) {
            return SocketEventDisposition::Applied;
        } else {
            // Active socket dropped: cancel & unfence any in-flight upgrade/resume racer BEFORE
            // allocating a fast-failover leg or entering Backoff/CircuitOpen.
            for extra in self.router.clear_racing_sockets(environment_id) {
                self.release_governor_socket(environment_id, &extra);
                self.cancel_or_close_socket(environment_id, &extra, SocketEvictionReason::Replaced);
            }
        }

        let host_enabled = self
            .catalog
            .get(environment_id)
            .is_some_and(|host| host.enabled);

        if was_active
            && host_enabled
            && self
                .governor
                .can_fast_failover(environment_id, close_code, now_ms)
        {
            let pref = self
                .catalog
                .get(environment_id)
                .map_or(RoutePreference::Auto, |h| h.route_preference);
            if let Some(leg) = self.router.plan_fast_failover(
                environment_id,
                failed_route_id.as_deref(),
                pref,
                now_ms,
            ) {
                self.governor
                    .record_fast_failover_drop(environment_id, now_ms);
                self.failovers_triggered = self.failovers_triggered.saturating_add(1);
                self.emit_dial_legs(environment_id, vec![leg], false, now_ms);
                self.sync_hub_failover_host_state(environment_id, now_ms);
                return SocketEventDisposition::Applied;
            }
        }

        let mut effects = GovernorEffects::default();
        self.governor.on_transport_failure(
            environment_id,
            close_code,
            reason,
            now_ms,
            &mut effects,
        );
        self.absorb_effects(effects);
        self.sync_hub_failover_host_state(environment_id, now_ms);
        SocketEventDisposition::Applied
    }

    /// Advance deterministic timers for direct idle/background close, OPT-4 quiet keepalives,
    /// backoff retries, and circuit breaker half-open probes.
    pub fn tick(&mut self, now_ms: u64) {
        self.observe_time(now_ms);
        // First, because what this tick changes can be due at once (a retry without jitter) and clears the mark again.
        self.ticked_at_ms = Some(now_ms);
        let mut effects = GovernorEffects::default();
        let racing = self.router.racing_hosts();
        let due_redials = self.governor.tick(now_ms, &racing, &mut effects);
        self.absorb_effects(effects);
        self.schedule_ranked_eligible_hosts(due_redials, now_ms);
        self.replace_marked_dials(now_ms);
        self.start_replacements(now_ms);
        self.tick_hub_failover_and_interest(now_ms);
    }

    /// Walk ranked eligible hosts and launch races only into currently free slots, so an
    /// unroutable host (e.g. `DirectOnly` with no hints) never starves later routable hosts.
    pub(crate) fn schedule_ranked_eligible_hosts(&mut self, ranked: Vec<String>, now_ms: u64) {
        for env_id in ranked {
            if !self.governor.has_free_slot_for(&env_id) {
                continue;
            }
            let _ = self.launch_race_for_host(&env_id, Vec::new(), now_ms);
        }
    }

    pub(crate) fn release_governor_socket(&mut self, environment_id: &str, socket_id: &str) {
        if let Some(event) = self.governor.release_socket(environment_id, socket_id) {
            self.events.push(event);
        }
    }

    /// Reconcile a catalog change against active router candidates, pending races, and governor demand.
    pub(crate) fn reconcile_catalog_host(&mut self, host: &CatalogHostEntry) {
        if !host.enabled {
            let mut effects = GovernorEffects::default();
            for socket_id in self.router.clear_sockets(&host.environment_id) {
                effects.commands.push(SupervisorCommand::CloseSocket {
                    environment_id: host.environment_id.clone(),
                    socket_id,
                    reason: SocketEvictionReason::Replaced,
                });
            }
            self.governor
                .on_disconnect_requested(&host.environment_id, &mut effects);
            self.absorb_effects(effects);
            return;
        }
        self.router
            .sync_catalog_candidates(&host.environment_id, candidates_from_catalog(host));
        let pruned = self
            .router
            .prune_disallowed_racing_sockets(&host.environment_id, host.route_preference);
        for socket_id in pruned {
            self.release_governor_socket(&host.environment_id, &socket_id);
            self.cancel_or_close_socket(
                &host.environment_id,
                &socket_id,
                SocketEvictionReason::Replaced,
            );
        }
        // If pruning removed the last pending leg while Connecting, reschedule eligible routes cleanly.
        if self.router.active_socket_id(&host.environment_id).is_none()
            && !self.router.has_racing_sockets(&host.environment_id)
            && matches!(
                self.governor.host_state(&host.environment_id),
                super::events::GovernorHostState::Connecting { .. }
            )
        {
            let now_ms = self.last_now_ms;
            let mut effects = GovernorEffects::default();
            self.governor
                .on_rejected_last_handshake(&host.environment_id, now_ms, &mut effects);
            self.absorb_effects(effects);
            if self
                .governor
                .is_dial_permitted(&host.environment_id, now_ms)
            {
                let _ = self.launch_race_for_host(&host.environment_id, Vec::new(), now_ms);
            }
        }
    }

    /// Cancel queued delayed dials and invalidate pending router racers on background/offline restriction.
    pub(crate) fn cancel_pending_dials_for_restriction(&mut self, effects: &mut GovernorEffects) {
        let host_ids: Vec<String> = self
            .catalog
            .entries()
            .into_iter()
            .map(|h| h.environment_id)
            .collect();
        for env_id in host_ids {
            let _ = self.router.clear_racing_sockets(&env_id);
        }
        let mut dropped_queued_dials = BTreeSet::new();
        self.commands.retain(|cmd| match cmd {
            SupervisorCommand::DialSocket { socket_id, .. } => {
                dropped_queued_dials.insert(socket_id.clone());
                false
            }
            _ => true,
        });
        effects.commands.retain(|cmd| {
            !matches!(
                cmd,
                SupervisorCommand::CloseSocket { socket_id, .. }
                    if dropped_queued_dials.contains(socket_id)
            )
        });
    }

    pub(crate) fn launch_race_for_host(
        &mut self,
        environment_id: &str,
        candidates: Vec<RouteCandidate>,
        now_ms: u64,
    ) -> Result<Vec<String>, SupervisorError> {
        let Some(host) = self.catalog.get(environment_id).cloned() else {
            return Err(SupervisorError::MachineNotFound {
                environment_id: environment_id.to_owned(),
            });
        };
        if !host.enabled || !self.governor.is_dial_permitted(environment_id, now_ms) {
            return Ok(Vec::new());
        }
        let is_upgrade = self.router.active_socket_id(environment_id).is_some();
        let (legs, replaced_racers) = self.router.plan_race(
            environment_id,
            candidates,
            host.route_preference,
            now_ms,
            true,
        );
        for old_racer in replaced_racers {
            self.release_governor_socket(environment_id, &old_racer);
            self.cancel_or_close_socket(environment_id, &old_racer, SocketEvictionReason::Replaced);
        }
        if legs.is_empty() {
            return Ok(Vec::new());
        }
        let ids: Vec<String> = legs.iter().map(|l| l.socket_id.clone()).collect();
        self.emit_dial_legs(environment_id, legs, is_upgrade, now_ms);
        Ok(ids)
    }

    pub(crate) fn emit_dial_legs(
        &mut self,
        environment_id: &str,
        legs: Vec<PlannedRaceLeg>,
        is_upgrade_beside_active: bool,
        now_ms: u64,
    ) {
        let Some(first) = legs.first() else {
            return;
        };
        let racer_meta = legs
            .get(1)
            .map(|leg| (leg.socket_id.as_str(), leg.candidate.route_kind));

        let mut effects = GovernorEffects::default();
        let role = self.governor.reserve_and_enter_connecting(
            DialReservation {
                environment_id,
                primary_socket_id: &first.socket_id,
                primary_route_kind: first.candidate.route_kind,
                racer: racer_meta,
                is_upgrade_beside_active,
                now_ms,
            },
            &mut effects,
        );
        self.absorb_effects(effects);

        for leg in legs {
            self.commands.push_back(SupervisorCommand::DialSocket {
                environment_id: environment_id.to_owned(),
                socket_id: leg.socket_id,
                route_id: leg.candidate.route_id,
                route_kind: leg.candidate.route_kind,
                endpoint: leg.candidate.endpoint,
                role,
                is_race: leg.is_race,
                delay_ms: leg.delay_ms,
            });
        }
    }

    /// Centralized socket cancellation: purges any un-dispatched `DialSocket` from `self.commands`
    /// without emitting a phantom `CloseSocket`, or emits one deduplicated `CloseSocket` if already dispatched.
    pub(crate) fn cancel_or_close_socket(
        &mut self,
        environment_id: &str,
        socket_id: &str,
        reason: SocketEvictionReason,
    ) {
        let before = self.commands.len();
        self.commands.retain(|cmd| {
            !matches!(
                cmd,
                SupervisorCommand::DialSocket { socket_id: id, .. } if id == socket_id
            )
        });
        if self.commands.len() < before {
            return;
        }
        let already_queued = self.commands.iter().any(|cmd| {
            matches!(
                cmd,
                SupervisorCommand::CloseSocket { socket_id: id, .. } if id == socket_id
            )
        });
        if !already_queued {
            self.commands.push_back(SupervisorCommand::CloseSocket {
                environment_id: environment_id.to_owned(),
                socket_id: socket_id.to_owned(),
                reason,
            });
        }
    }

    pub(crate) fn absorb_effects(&mut self, effects: GovernorEffects) {
        if !effects.commands.is_empty() || !effects.events.is_empty() {
            self.ticked_at_ms = None;
        }
        for cmd in effects.commands {
            if let SupervisorCommand::CloseSocket {
                environment_id,
                socket_id,
                reason,
            } = cmd
            {
                let _ =
                    self.router
                        .on_socket_terminated(&environment_id, &socket_id, self.last_now_ms);
                self.cancel_or_close_socket(&environment_id, &socket_id, reason);
                if matches!(
                    reason,
                    SocketEvictionReason::Replaced
                        | SocketEvictionReason::Idle
                        | SocketEvictionReason::SwitchGrace
                        | SocketEvictionReason::Background
                        | SocketEvictionReason::KeepaliveTimeout
                ) && !self.governor.slots.holds_slot(&environment_id)
                {
                    for extra in self.router.clear_sockets(&environment_id) {
                        self.cancel_or_close_socket(&environment_id, &extra, reason);
                    }
                }
            } else {
                self.commands.push_back(cmd);
            }
        }
        let mut changed_hosts = Vec::new();
        for event in effects.events {
            match &event {
                SupervisorEvent::SocketEvicted {
                    environment_id,
                    role: SocketRole::Direct,
                    reason,
                    ..
                } if !matches!(reason, SocketEvictionReason::Replaced) => {
                    self.interest_folder.on_peer_evicted(environment_id);
                }
                SupervisorEvent::HostStateChanged { environment_id, .. }
                    if !changed_hosts.iter().any(|id| id == environment_id) =>
                {
                    changed_hosts.push(environment_id.clone());
                }
                _ => {}
            }
            self.events.push(event);
        }
        if self.hub_failover_enabled && !self.syncing_hub_failover {
            let now_ms = self.last_now_ms;
            for env_id in changed_hosts {
                self.sync_hub_failover_host_state(&env_id, now_ms);
            }
        }
    }
}
