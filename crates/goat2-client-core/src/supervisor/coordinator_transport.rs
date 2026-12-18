//! Transport, parallel route racing, fast failover, and 1:1 `socket_id` fencing methods
//! on [`ConnectionSupervisor`].

use super::coordinator::ConnectionSupervisor;
use super::events::{
    NetworkConnectivity, RouteCandidate, SocketEventDisposition, SocketEvictionReason,
    SupervisorCommand, SupervisorEvent,
};
use super::governor::GovernorEffects;
use super::route_race::{PlannedRaceLeg, RaceWinOutcome};
use super::types::{
    CatalogHostEntry, MachineConnectionKind, RouteKind, RoutePreference, SupervisorError,
};

impl ConnectionSupervisor {
    /// Request connection to `environment_id` using supplied or catalog-derived route candidates.
    pub fn request_connect(
        &mut self,
        environment_id: &str,
        candidates: Vec<RouteCandidate>,
        now_ms: u64,
    ) -> Result<Vec<String>, SupervisorError> {
        let Some(host) = self.catalog.get(environment_id) else {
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
        let resolved = if candidates.is_empty() {
            candidates_from_catalog(host)
        } else {
            candidates
        };
        if resolved.is_empty() {
            return Err(SupervisorError::InvalidInput {
                field: "candidates".into(),
                reason: "no route candidates available".into(),
            });
        }
        self.router
            .register_candidates(environment_id, resolved.clone());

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

        if !was_active
            && (self.router.active_socket_id(environment_id).is_some()
                || self.router.has_racing_sockets(environment_id))
        {
            return SocketEventDisposition::Applied;
        }

        if was_active && self.governor.can_fast_failover(environment_id, close_code) {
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
                self.emit_dial_legs(environment_id, vec![leg], now_ms);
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

    pub(crate) fn launch_race_for_host(
        &mut self,
        environment_id: &str,
        candidates: Vec<RouteCandidate>,
        now_ms: u64,
    ) -> Result<Vec<String>, SupervisorError> {
        let Some(host) = self.catalog.get(environment_id) else {
            return Err(SupervisorError::MachineNotFound {
                environment_id: environment_id.to_owned(),
            });
        };
        if self.governor.is_background_restricted()
            || self.governor.connectivity() == NetworkConnectivity::Offline
            || self.governor.is_revoked(environment_id)
        {
            return Ok(Vec::new());
        }
        let pref = host.route_preference;
        let (legs, replaced_racers) =
            self.router
                .plan_race(environment_id, candidates, pref, now_ms);
        for old_racer in replaced_racers {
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
        self.emit_dial_legs(environment_id, legs, now_ms);
        Ok(ids)
    }

    fn emit_dial_legs(&mut self, environment_id: &str, legs: Vec<PlannedRaceLeg>, now_ms: u64) {
        let Some(first) = legs.first() else {
            return;
        };
        let mut effects = GovernorEffects::default();
        let role = if self.router.active_socket_id(environment_id).is_some() {
            self.governor.resolve_role(environment_id)
        } else {
            self.governor.enter_connecting(
                environment_id,
                &first.socket_id,
                first.candidate.route_kind,
                now_ms,
                &mut effects,
            )
        };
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
                if matches!(
                    reason,
                    SocketEvictionReason::Replaced
                        | SocketEvictionReason::Idle
                        | SocketEvictionReason::SwitchGrace
                        | SocketEvictionReason::Background
                ) {
                    for extra in self.router.clear_sockets(environment_id) {
                        self.commands.push_back(SupervisorCommand::CloseSocket {
                            environment_id: environment_id.clone(),
                            socket_id: extra,
                            reason,
                        });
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

fn candidates_from_catalog(host: &CatalogHostEntry) -> Vec<RouteCandidate> {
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
