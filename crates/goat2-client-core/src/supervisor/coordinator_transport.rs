//! Transport, parallel route racing, fast failover, catalog reconciliation, and 1:1 `socket_id`
//! fencing methods on [`ConnectionSupervisor`].

use std::collections::BTreeSet;

use super::coordinator::ConnectionSupervisor;
use super::events::{
    RouteCandidate, SocketEventDisposition, SocketEvictionReason, SupervisorCommand,
    SupervisorEvent,
};
use super::governor::{DialReservation, GovernorEffects};
use super::route_race::{PlannedRaceLeg, RaceWinOutcome};
use super::types::{
    CatalogHostEntry, MachineConnectionKind, PEN_OVER_CAP_CLOSE_CODE, RouteKind, RoutePreference,
    SupervisorError,
};

impl ConnectionSupervisor {
    /// Request connection to `environment_id` using supplied or catalog-derived route candidates.
    pub fn request_connect(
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
        if !host.enabled {
            return Err(SupervisorError::InvalidInput {
                field: "environment_id".into(),
                reason: "host is disabled".into(),
            });
        }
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

        // Preserve existing failover route pool when probing a subset while already connected.
        let has_active = self.router.active_socket_id(environment_id).is_some();
        self.router.register_candidates(
            environment_id,
            resolved.clone(),
            !has_active,
            !is_explicit,
        );

        let mut effects = GovernorEffects::default();
        let can_dial = self
            .governor
            .mark_connect_desired(environment_id, now_ms, &mut effects);
        self.absorb_effects(effects);

        if !can_dial {
            return Ok(Vec::new());
        }
        self.launch_race_for_host(environment_id, resolved, now_ms)
    }

    /// Explicitly disconnect `environment_id` and close all fenced sockets.
    pub fn request_disconnect(&mut self, environment_id: &str) -> Result<(), SupervisorError> {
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
        Ok(())
    }

    /// Mark a host revoked, closing all sockets and forbidding future automatic redials.
    pub fn revoke_host(&mut self, environment_id: &str) -> Result<(), SupervisorError> {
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
        let host_enabled = self
            .catalog
            .get(environment_id)
            .is_some_and(|host| host.enabled);
        // Reject promotion if the host was disabled, revoked, or placed under 4430/circuit cooldown.
        if !host_enabled || !self.governor.is_dial_permitted(environment_id, now_ms) {
            if self
                .router
                .on_socket_terminated(environment_id, socket_id, now_ms)
                .is_some()
            {
                self.governor.release_socket(environment_id, socket_id);
                self.commands.push_back(SupervisorCommand::CloseSocket {
                    environment_id: environment_id.to_owned(),
                    socket_id: socket_id.to_owned(),
                    reason: SocketEvictionReason::Replaced,
                });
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
                self.governor
                    .release_socket(environment_id, &rejected_socket_id);
                self.commands.push_back(SupervisorCommand::CloseSocket {
                    environment_id: environment_id.to_owned(),
                    socket_id: rejected_socket_id,
                    reason: SocketEvictionReason::RaceLost,
                });
                SocketEventDisposition::Applied
            }
            RaceWinOutcome::Promoted {
                candidate,
                loser_socket_ids,
            } => {
                for loser in loser_socket_ids {
                    self.governor.release_socket(environment_id, &loser);
                    self.commands.push_back(SupervisorCommand::CloseSocket {
                        environment_id: environment_id.to_owned(),
                        socket_id: loser,
                        reason: SocketEvictionReason::RaceLost,
                    });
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
        if !self.router.is_active_socket(environment_id, socket_id) {
            self.stale_socket_events_dropped = self.stale_socket_events_dropped.saturating_add(1);
            return SocketEventDisposition::StaleDropped;
        }
        self.governor.on_activity(environment_id, socket_id, now_ms);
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
            if was_active {
                // Cancel any pending upgrade/resume racers so they cannot bypass the 4430 floor.
                for extra in self.router.clear_racing_sockets(environment_id) {
                    self.governor.release_socket(environment_id, &extra);
                    self.commands.push_back(SupervisorCommand::CloseSocket {
                        environment_id: environment_id.to_owned(),
                        socket_id: extra,
                        reason: SocketEvictionReason::Replaced,
                    });
                }
            }
        }

        if !was_active {
            self.governor.release_socket(environment_id, socket_id);
            if self.router.active_socket_id(environment_id).is_some()
                || self.router.has_racing_sockets(environment_id)
            {
                return SocketEventDisposition::Applied;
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
                return SocketEventDisposition::Applied;
            }
        }

        // Entering Backoff / CircuitOpen / Suspended clears any remaining racing sockets too.
        for extra in self.router.clear_racing_sockets(environment_id) {
            self.commands.push_back(SupervisorCommand::CloseSocket {
                environment_id: environment_id.to_owned(),
                socket_id: extra,
                reason: SocketEvictionReason::Replaced,
            });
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
        SocketEventDisposition::Applied
    }

    /// Advance deterministic timers for direct idle/background close, OPT-4 quiet keepalives,
    /// backoff retries, and circuit breaker half-open probes.
    pub fn tick(&mut self, now_ms: u64) {
        let mut effects = GovernorEffects::default();
        let due_redials = self.governor.tick(now_ms, &mut effects);
        self.absorb_effects(effects);
        for env_id in due_redials {
            let _ = self.launch_race_for_host(&env_id, Vec::new(), now_ms);
        }
    }

    /// Reconcile a catalog change against active router candidates and governor demand.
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
    }

    /// Cancel queued delayed dials and invalidate pending router racers when entering background.
    pub(crate) fn cancel_pending_dials_for_background(&mut self, effects: &mut GovernorEffects) {
        let host_ids: Vec<String> = self
            .catalog
            .entries()
            .into_iter()
            .map(|h| h.environment_id)
            .collect();
        for env_id in host_ids {
            let _ = self.router.clear_racing_sockets(&env_id);
        }
        // Drop any un-dispatched DialSocket commands sitting in the outbound queue,
        // and omit phantom CloseSocket commands for dials that were never dispatched.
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
            self.governor.release_socket(environment_id, &old_racer);
            self.commands.push_back(SupervisorCommand::CloseSocket {
                environment_id: environment_id.to_owned(),
                socket_id: old_racer,
                reason: SocketEvictionReason::Replaced,
            });
        }
        if legs.is_empty() {
            return Ok(Vec::new());
        }
        let ids: Vec<String> = legs.iter().map(|l| l.socket_id.clone()).collect();
        self.emit_dial_legs(environment_id, legs, is_upgrade, now_ms);
        Ok(ids)
    }

    fn emit_dial_legs(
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

    pub(crate) fn absorb_effects(&mut self, effects: GovernorEffects) {
        let mut emitted_closes: BTreeSet<String> = BTreeSet::new();
        for cmd in effects.commands {
            if let SupervisorCommand::CloseSocket {
                ref environment_id,
                ref socket_id,
                reason,
            } = cmd
            {
                let _ = self
                    .router
                    .on_socket_terminated(environment_id, socket_id, 0);
                // Drop any un-dispatched DialSocket for the evicted socket.
                self.commands.retain(|queued| {
                    !matches!(
                        queued,
                        SupervisorCommand::DialSocket {
                            socket_id: queued_id,
                            ..
                        } if queued_id == socket_id
                    )
                });
                if !emitted_closes.insert(socket_id.clone()) {
                    continue;
                }
                if matches!(
                    reason,
                    SocketEvictionReason::Replaced
                        | SocketEvictionReason::Idle
                        | SocketEvictionReason::SwitchGrace
                        | SocketEvictionReason::Background
                ) && !self.governor.slots.holds_slot(environment_id)
                {
                    for extra in self.router.clear_sockets(environment_id) {
                        if emitted_closes.insert(extra.clone()) {
                            self.commands.push_back(SupervisorCommand::CloseSocket {
                                environment_id: environment_id.clone(),
                                socket_id: extra,
                                reason,
                            });
                        }
                    }
                }
            }
            self.commands.push_back(cmd);
        }
        for event in effects.events {
            self.events.push(event);
        }
    }
}

pub(crate) fn candidates_from_catalog(host: &CatalogHostEntry) -> Vec<RouteCandidate> {
    let mut out = Vec::new();
    for hint in &host.direct_addresses {
        out.push(RouteCandidate {
            route_id: format!("direct:{}:{}", hint.address, hint.port),
            route_kind: hint.route_kind,
            endpoint: format!("{}:{}", hint.address, hint.port),
            rtt_estimate_ms: None,
        });
    }
    let fallback_kind = match host.connection_kind {
        MachineConnectionKind::Pen => RouteKind::PenRelay,
        MachineConnectionKind::CloudRelay => RouteKind::CloudRelay,
        MachineConnectionKind::DirectLan => RouteKind::DirectLan,
        MachineConnectionKind::Tailscale => RouteKind::Tailscale,
    };
    if !fallback_kind.is_direct() || out.is_empty() {
        out.push(RouteCandidate {
            route_id: format!("relay:{}", host.environment_id),
            route_kind: fallback_kind,
            endpoint: format!("relay://{}", host.environment_id),
            rtt_estimate_ms: None,
        });
    }
    out
}
