//! OPT-4 lifecycle & quiet keepalive, OPT-8 hidden-tab subscription freeze, unified role-aware
//! eligibility reconciliation, and deterministic timer ticking.

use std::collections::BTreeSet;

use crate::contracts::{AppLifecyclePhase, ClientSurface};

use super::events::{
    GovernorHostState, NetworkConnectivity, SocketEvictionReason, SocketRole,
    SubscriptionFreezeReason, SupervisorCommand, SupervisorEvent,
};
use super::governor::{ConnectionGovernor, GovernorEffects};
use super::link_probe::{LinkProbe, ProbeKind};
use super::types::{ConnectionStatus, QUIET_RESUME_MS, REPLACEMENT_LIMIT_MS};

/// True for background-only directives that become stale once lifecycle returns to
/// `Active` or `Foregrounding`.
pub(crate) fn is_stale_background_command(cmd: &SupervisorCommand) -> bool {
    matches!(
        cmd,
        SupervisorCommand::CloseSocket {
            reason: SocketEvictionReason::Background,
            ..
        } | SupervisorCommand::FreezeSubscriptions {
            reason: SubscriptionFreezeReason::AppBackground
                | SubscriptionFreezeReason::AppResigning,
        }
    )
}

impl ConnectionGovernor {
    pub(crate) fn set_lifecycle_phase(
        &mut self,
        phase: AppLifecyclePhase,
        now_ms: u64,
        effects: &mut GovernorEffects,
    ) -> Vec<String> {
        let prev = self.lifecycle;
        self.lifecycle = phase;
        self.reconcile_subscription_freeze(effects);
        if prev == phase {
            return Vec::new();
        }
        self.slots.on_lifecycle_change(phase, now_ms);

        match phase {
            AppLifecyclePhase::Background | AppLifecyclePhase::Resigning => {
                self.enter_background_restriction(now_ms, effects);
                Vec::new()
            }
            AppLifecyclePhase::Foregrounding | AppLifecyclePhase::Active => {
                effects
                    .commands
                    .retain(|cmd| !is_stale_background_command(cmd));
                let env_ids: Vec<String> = self.hosts.keys().cloned().collect();
                for env_id in env_ids {
                    if let Some(entry) = self.hosts.get_mut(&env_id)
                        && !entry.revoked
                    {
                        // Time in the background is no time a person waited.
                        if let Some(since) = &mut entry.outage_since_ms {
                            *since = now_ms;
                        }
                        if let GovernorHostState::Connected {
                            socket_id,
                            last_activity_at_ms,
                            ..
                        } = &entry.state
                            && now_ms.saturating_sub(*last_activity_at_ms) >= QUIET_RESUME_MS
                        {
                            let sock_id = socket_id.clone();
                            entry.probe.get_or_insert_with(|| {
                                LinkProbe::new(ProbeKind::Routine, now_ms, None)
                            });
                            effects.commands.push(SupervisorCommand::ProbeSocket {
                                environment_id: env_id,
                                socket_id: sock_id,
                            });
                        } else if matches!(
                            entry.state,
                            GovernorHostState::Suspended {
                                resume_desired: true,
                                ..
                            }
                        ) {
                            entry.backoff.reset_on_network_change();
                        }
                    }
                }
                self.reconcile_eligible_hosts(now_ms, effects)
            }
        }
    }

    pub(crate) fn set_tab_visible(&mut self, visible: bool, effects: &mut GovernorEffects) {
        self.tab_visible = visible;
        self.reconcile_subscription_freeze(effects);
    }

    pub(crate) fn set_client_surface(
        &mut self,
        surface: ClientSurface,
        now_ms: u64,
        effects: &mut GovernorEffects,
    ) -> Vec<String> {
        let was_bg = self.is_background_restricted();
        let focused = match &surface {
            ClientSurface::Thread { environment_id, .. }
            | ClientSurface::Bot { environment_id, .. }
            | ClientSurface::Terminal { environment_id, .. }
            | ClientSurface::Review { environment_id, .. } => Some(environment_id.clone()),
            ClientSurface::Workspace | ClientSurface::Background => None,
        };
        self.surface = surface;
        self.reconcile_subscription_freeze(effects);
        if focused.is_some() {
            self.focus_host(focused, now_ms);
        }
        let now_bg = self.is_background_restricted();
        if !was_bg && now_bg {
            self.enter_background_restriction(now_ms, effects);
            return Vec::new();
        }
        if was_bg && !now_bg {
            return self.reconcile_eligible_hosts(now_ms, effects);
        }
        Vec::new()
    }

    pub(crate) fn set_connectivity(
        &mut self,
        connectivity: NetworkConnectivity,
        now_ms: u64,
        effects: &mut GovernorEffects,
    ) -> Vec<String> {
        let prev = self.connectivity;
        self.connectivity = connectivity;
        if connectivity == NetworkConnectivity::Offline {
            // Interrupt pending unconnected dials cleanly while preserving `desired = true`.
            for cancelled in self.slots.clear_pending_dials() {
                effects.commands.push(SupervisorCommand::CloseSocket {
                    environment_id: cancelled.environment_id,
                    socket_id: cancelled.socket_id,
                    reason: SocketEvictionReason::Replaced,
                });
            }
            let env_ids: Vec<String> = self.hosts.keys().cloned().collect();
            for env_id in env_ids {
                if let Some(entry) = self.hosts.get_mut(&env_id)
                    && matches!(entry.state, GovernorHostState::Connecting { .. })
                {
                    entry.state = GovernorHostState::Disconnected;
                    effects.events.push(SupervisorEvent::HostStateChanged {
                        environment_id: env_id.clone(),
                        state: GovernorHostState::Disconnected,
                        status: ConnectionStatus::Disconnected,
                    });
                }
                if let Some(entry) = self.hosts.get_mut(&env_id)
                    && entry.probe.as_ref().is_some_and(LinkProbe::is_recovery)
                {
                    entry.probe = None;
                }
            }
            return Vec::new();
        }
        if prev != NetworkConnectivity::Online && connectivity == NetworkConnectivity::Online {
            return self.on_network_path_changed(now_ms, effects);
        }
        Vec::new()
    }

    pub(crate) fn on_network_path_changed(
        &mut self,
        now_ms: u64,
        effects: &mut GovernorEffects,
    ) -> Vec<String> {
        for entry in self.hosts.values_mut() {
            entry.backoff.reset_on_network_change();
            if !entry.revoked && entry.backoff.over_cap_until_ms(now_ms).is_none() {
                entry.consecutive_failures = 0;
                entry.circuit_open_until_ms = None;
            }
        }
        self.reconcile_eligible_hosts(now_ms, effects)
    }

    pub(crate) fn on_background_quiesce(&mut self, now_ms: u64, effects: &mut GovernorEffects) {
        for evicted in self.slots.on_background_quiesce(self.lifecycle, now_ms) {
            self.apply_eviction(evicted, effects);
        }
    }

    /// Transition a host whose last pending handshake was rejected (offline, 4430, circuit, or bg)
    /// out of `Connecting` so it never strands with zero sockets.
    pub(crate) fn on_rejected_last_handshake(
        &mut self,
        environment_id: &str,
        now_ms: u64,
        effects: &mut GovernorEffects,
    ) {
        self.slots.clear_host(environment_id);
        let is_bg = self.is_background_restricted();
        let entry = self.hosts.entry(environment_id.to_owned()).or_default();
        entry.probe = None;
        let next_state = if entry.revoked || !entry.desired {
            GovernorHostState::Disconnected
        } else if is_bg {
            GovernorHostState::Suspended {
                resume_desired: true,
                suspended_at_ms: now_ms,
            }
        } else if let Some(until) = entry.circuit_open_until_ms.filter(|&u| u > now_ms) {
            GovernorHostState::CircuitOpen {
                opened_at_ms: now_ms,
                cooldown_until_ms: until,
                consecutive_failures: entry.consecutive_failures,
                reason: if entry.last_error.is_empty() {
                    "circuit_open".into()
                } else {
                    entry.last_error.clone()
                },
            }
        } else if let Some(until) = entry.backoff.over_cap_until_ms(now_ms) {
            GovernorHostState::Backoff {
                attempt: entry.backoff.attempt(),
                retry_at_ms: until,
                last_error: "ERR_PEN_OVER_CAP".into(),
            }
        } else {
            GovernorHostState::Disconnected
        };
        if entry.state != next_state {
            entry.state = next_state.clone();
            let status = entry.state.to_connection_status(entry.revoked);
            effects.events.push(SupervisorEvent::HostStateChanged {
                environment_id: environment_id.to_owned(),
                state: next_state,
                status,
            });
        }
    }

    /// Cancel pending unconnected dials and suspend desired hosts when background restrictions begin.
    fn enter_background_restriction(&mut self, now_ms: u64, effects: &mut GovernorEffects) {
        for cancelled in self.slots.clear_pending_dials() {
            effects.commands.push(SupervisorCommand::CloseSocket {
                environment_id: cancelled.environment_id,
                socket_id: cancelled.socket_id,
                reason: SocketEvictionReason::Background,
            });
        }
        let env_ids: Vec<String> = self.hosts.keys().cloned().collect();
        for env_id in env_ids {
            if let Some(entry) = self.hosts.get_mut(&env_id) {
                // Clear pre-background probes so a fresh `ProbeSocket` deadline is armed
                // on foreground resume rather than immediately killing the socket on wakeup.
                entry.probe = None;
                entry.old_path_dial_ms = None;
                if !entry.revoked
                    && entry.desired
                    && !matches!(
                        entry.state,
                        GovernorHostState::Connected { .. } | GovernorHostState::Suspended { .. }
                    )
                {
                    entry.state = GovernorHostState::Suspended {
                        resume_desired: true,
                        suspended_at_ms: now_ms,
                    };
                    effects.events.push(SupervisorEvent::HostStateChanged {
                        environment_id: env_id,
                        state: entry.state.clone(),
                        status: ConnectionStatus::Suspended,
                    });
                }
            }
        }
    }

    /// Role-aware eligibility reconciliation: restores preserved 4430/circuit deadlines without
    /// dialing early, and returns eligible hosts ranked by priority (`Home` before `Direct`,
    /// `home_host_id` and `focused_host_id` first) so callers can advance past unroutable hosts
    /// until free slots are actually reserved.
    pub(crate) fn reconcile_eligible_hosts(
        &mut self,
        now_ms: u64,
        effects: &mut GovernorEffects,
    ) -> Vec<String> {
        if self.is_background_restricted() || self.connectivity == NetworkConnectivity::Offline {
            return Vec::new();
        }
        let mut ready = Vec::new();
        let env_ids: Vec<String> = self.hosts.keys().cloned().collect();
        for env_id in env_ids {
            let Some(entry) = self.hosts.get_mut(&env_id) else {
                continue;
            };
            if entry.revoked || !entry.desired {
                continue;
            }
            if matches!(
                entry.state,
                GovernorHostState::Connected { .. } | GovernorHostState::Connecting { .. }
            ) {
                continue;
            }
            if let Some(until) = entry.circuit_open_until_ms
                && until > now_ms
            {
                let next = GovernorHostState::CircuitOpen {
                    opened_at_ms: now_ms,
                    cooldown_until_ms: until,
                    consecutive_failures: entry.consecutive_failures,
                    reason: if entry.last_error.is_empty() {
                        "circuit_open".into()
                    } else {
                        entry.last_error.clone()
                    },
                };
                if entry.state != next {
                    entry.state = next.clone();
                    effects.events.push(SupervisorEvent::HostStateChanged {
                        environment_id: env_id,
                        state: next,
                        status: ConnectionStatus::Reconnecting,
                    });
                }
                continue;
            }
            if let Some(until) = entry.backoff.over_cap_until_ms(now_ms) {
                let next = GovernorHostState::Backoff {
                    attempt: entry.backoff.attempt(),
                    retry_at_ms: until,
                    last_error: "ERR_PEN_OVER_CAP".into(),
                };
                if entry.state != next {
                    entry.state = next.clone();
                    effects.events.push(SupervisorEvent::HostStateChanged {
                        environment_id: env_id,
                        state: next,
                        status: ConnectionStatus::Reconnecting,
                    });
                }
                continue;
            }
            ready.push(env_id);
        }

        self.rank_eligible_candidates(ready)
    }

    /// True if `environment_id`'s resolved role currently has a free slot without evicting another host.
    pub(crate) fn has_free_slot_for(&self, environment_id: &str) -> bool {
        match self.slots.resolve_role(environment_id) {
            SocketRole::Home => !self.slots.has_home_slot(),
            SocketRole::Direct => {
                self.slots.max_active_sockets() >= 2 && !self.slots.has_direct_slot()
            }
        }
    }

    fn rank_eligible_candidates(&self, candidates: Vec<String>) -> Vec<String> {
        let home_id = self.slots.home_host_id();
        let focused_id = self.slots.focused_host_id();
        let mut home_cands = Vec::new();
        let mut direct_cands = Vec::new();
        for id in candidates {
            match self.slots.resolve_role(&id) {
                SocketRole::Home => home_cands.push(id),
                SocketRole::Direct => direct_cands.push(id),
            }
        }
        home_cands.sort_by(|a, b| {
            let ka = if home_id == Some(a.as_str()) {
                0u8
            } else if focused_id == Some(a.as_str()) {
                1u8
            } else {
                2u8
            };
            let kb = if home_id == Some(b.as_str()) {
                0u8
            } else if focused_id == Some(b.as_str()) {
                1u8
            } else {
                2u8
            };
            ka.cmp(&kb).then_with(|| a.cmp(b))
        });
        direct_cands.sort_by(|a, b| {
            let ka = if focused_id == Some(a.as_str()) {
                0u8
            } else {
                1u8
            };
            let kb = if focused_id == Some(b.as_str()) {
                0u8
            } else {
                1u8
            };
            ka.cmp(&kb).then_with(|| a.cmp(b))
        });
        home_cands.extend(direct_cands);
        home_cands
    }

    /// Advances every timer. `racing` names the hosts with a dial on its way beside their socket.
    pub(crate) fn tick(
        &mut self,
        now_ms: u64,
        racing: &BTreeSet<String>,
        effects: &mut GovernorEffects,
    ) -> Vec<String> {
        for evicted in self.slots.tick_direct_timer(now_ms) {
            self.apply_eviction(evicted, effects);
        }

        let is_bg = self.is_background_restricted();
        let is_offline = self.connectivity == NetworkConnectivity::Offline;
        let keepalive_interval = self.keepalive_interval_ms();
        let quick = self.is_keepalive_quick();

        let mut due_redials = Vec::new();
        let mut expired_keepalives: Vec<(String, String)> = Vec::new();
        let env_ids: Vec<String> = self.hosts.keys().cloned().collect();
        for env_id in env_ids {
            let Some(entry) = self.hosts.get_mut(&env_id) else {
                continue;
            };
            if entry.revoked {
                continue;
            }
            match &entry.state {
                GovernorHostState::Connected {
                    socket_id,
                    last_activity_at_ms,
                    ..
                } => {
                    if is_bg {
                        continue;
                    }
                    if let Some(probe) = &mut entry.probe
                        && probe.has_run_out(now_ms)
                    {
                        if probe.is_recovery() && (racing.contains(&env_id) || probe.holds_to_limit)
                        {
                            let since = *probe
                                .expired_at_ms
                                .get_or_insert(now_ms.min(probe.answer_due_ms));
                            if now_ms < since.saturating_add(REPLACEMENT_LIMIT_MS) {
                                continue;
                            }
                        }
                        expired_keepalives.push((env_id, socket_id.clone()));
                        continue;
                    }
                    if entry.probe.as_ref().is_some_and(LinkProbe::is_recovery) {
                        continue;
                    }
                    if now_ms.saturating_sub(*last_activity_at_ms) < keepalive_interval {
                        self.keepalive_pings_skipped =
                            self.keepalive_pings_skipped.saturating_add(1);
                    } else if entry
                        .last_keepalive_sent_at_ms
                        .is_none_or(|sent| now_ms.saturating_sub(sent) >= keepalive_interval)
                    {
                        let sock_id = socket_id.clone();
                        entry.last_keepalive_sent_at_ms = Some(now_ms);
                        let answer = quick.then(|| entry.answer_time_ms());
                        entry.probe.get_or_insert_with(|| {
                            LinkProbe::new(ProbeKind::Routine, now_ms, answer)
                        });
                        self.keepalive_pings_sent = self.keepalive_pings_sent.saturating_add(1);
                        effects.commands.push(SupervisorCommand::SendKeepalivePing {
                            environment_id: env_id,
                            socket_id: sock_id,
                        });
                    }
                }
                GovernorHostState::Backoff { retry_at_ms, .. } if now_ms >= *retry_at_ms => {
                    if is_bg {
                        self.background_redials_suppressed =
                            self.background_redials_suppressed.saturating_add(1);
                        entry.state = GovernorHostState::Suspended {
                            resume_desired: true,
                            suspended_at_ms: now_ms,
                        };
                        effects.events.push(SupervisorEvent::HostStateChanged {
                            environment_id: env_id,
                            state: entry.state.clone(),
                            status: ConnectionStatus::Suspended,
                        });
                    } else if entry.desired
                        && !is_offline
                        && entry.backoff.over_cap_until_ms(now_ms).is_none()
                    {
                        due_redials.push(env_id);
                    }
                }
                GovernorHostState::CircuitOpen {
                    cooldown_until_ms, ..
                } if now_ms >= *cooldown_until_ms => {
                    if is_bg {
                        self.background_redials_suppressed =
                            self.background_redials_suppressed.saturating_add(1);
                    } else if entry.desired
                        && !is_offline
                        && entry.backoff.over_cap_until_ms(now_ms).is_none()
                    {
                        entry.circuit_open_until_ms = None;
                        due_redials.push(env_id);
                    }
                }
                GovernorHostState::Suspended {
                    resume_desired: true,
                    ..
                }
                | GovernorHostState::Disconnected
                    if !is_bg
                        && !is_offline
                        && entry.desired
                        && entry.backoff.over_cap_until_ms(now_ms).is_none()
                        && entry
                            .circuit_open_until_ms
                            .is_none_or(|until| until <= now_ms) =>
                {
                    due_redials.push(env_id);
                }
                _ => {}
            }
        }
        for (env_id, socket_id) in expired_keepalives {
            self.close_silent_socket(&env_id, socket_id, now_ms, effects);
        }
        self.rank_eligible_candidates(due_redials)
    }

    pub(crate) fn compute_freeze_reason(&self) -> Option<SubscriptionFreezeReason> {
        match self.lifecycle {
            AppLifecyclePhase::Background => Some(SubscriptionFreezeReason::AppBackground),
            AppLifecyclePhase::Resigning => Some(SubscriptionFreezeReason::AppResigning),
            AppLifecyclePhase::Active | AppLifecyclePhase::Foregrounding => {
                if !self.tab_visible {
                    Some(SubscriptionFreezeReason::HiddenTab)
                } else if matches!(self.surface, ClientSurface::Background) {
                    Some(SubscriptionFreezeReason::BackgroundSurface)
                } else {
                    None
                }
            }
        }
    }

    pub(crate) fn reconcile_subscription_freeze(&mut self, effects: &mut GovernorEffects) {
        let next = self.compute_freeze_reason();
        match (self.frozen_reason, next) {
            (None, Some(reason)) => {
                self.frozen_reason = Some(reason);
                effects
                    .commands
                    .push(SupervisorCommand::FreezeSubscriptions { reason });
                effects
                    .events
                    .push(SupervisorEvent::SubscriptionsFrozen { reason });
            }
            (Some(_), None) => {
                self.frozen_reason = None;
                effects
                    .commands
                    .push(SupervisorCommand::UnfreezeSubscriptions);
                effects.events.push(SupervisorEvent::SubscriptionsUnfrozen);
            }
            (Some(_), Some(reason)) => {
                self.frozen_reason = Some(reason);
            }
            (None, None) => {}
        }
    }
}
