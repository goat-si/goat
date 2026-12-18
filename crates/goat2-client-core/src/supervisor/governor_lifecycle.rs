//! OPT-4 lifecycle & quiet keepalive, OPT-8 hidden-tab subscription freeze, and deterministic timer ticking.

use crate::contracts::{AppLifecyclePhase, ClientSurface};

use super::events::{
    GovernorHostState, NetworkConnectivity, SubscriptionFreezeReason, SupervisorCommand,
    SupervisorEvent,
};
use super::governor::{ConnectionGovernor, GovernorEffects};
use super::types::{ConnectionStatus, QUIET_RESUME_MS};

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

        let mut hosts_to_resume = Vec::new();
        let env_ids: Vec<String> = self.hosts.keys().cloned().collect();
        match phase {
            AppLifecyclePhase::Background | AppLifecyclePhase::Resigning => {
                for env_id in env_ids {
                    if let Some(entry) = self.hosts.get_mut(&env_id)
                        && !entry.revoked
                        && entry.desired
                        && matches!(
                            entry.state,
                            GovernorHostState::Backoff { .. }
                                | GovernorHostState::CircuitOpen { .. }
                                | GovernorHostState::Disconnected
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
            AppLifecyclePhase::Foregrounding | AppLifecyclePhase::Active => {
                for env_id in env_ids {
                    let Some(entry) = self.hosts.get_mut(&env_id) else {
                        continue;
                    };
                    if entry.revoked {
                        continue;
                    }
                    match &entry.state {
                        GovernorHostState::Suspended {
                            resume_desired: true,
                            ..
                        } => {
                            entry.backoff.reset_on_network_change();
                            hosts_to_resume.push(env_id);
                        }
                        GovernorHostState::Connected {
                            socket_id,
                            last_activity_at_ms,
                            ..
                        } if now_ms.saturating_sub(*last_activity_at_ms) >= QUIET_RESUME_MS => {
                            effects.commands.push(SupervisorCommand::ProbeSocket {
                                environment_id: env_id,
                                socket_id: socket_id.clone(),
                            });
                        }
                        _ => {}
                    }
                }
            }
        }
        hosts_to_resume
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
    ) {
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
    }

    pub(crate) fn set_connectivity(
        &mut self,
        connectivity: NetworkConnectivity,
        now_ms: u64,
    ) -> Vec<String> {
        let prev = self.connectivity;
        self.connectivity = connectivity;
        if prev == NetworkConnectivity::Offline && connectivity == NetworkConnectivity::Online {
            return self.on_network_path_changed(now_ms);
        }
        Vec::new()
    }

    pub(crate) fn on_network_path_changed(&mut self, now_ms: u64) -> Vec<String> {
        let is_bg = self.is_background_restricted();
        let is_offline = self.connectivity == NetworkConnectivity::Offline;
        let mut eligible = Vec::new();
        for (env_id, entry) in &mut self.hosts {
            entry.backoff.reset_on_network_change();
            if !entry.revoked
                && entry.desired
                && !is_bg
                && !is_offline
                && entry.backoff.over_cap_until_ms(now_ms).is_none()
                && matches!(
                    entry.state,
                    GovernorHostState::Backoff { .. }
                        | GovernorHostState::CircuitOpen { .. }
                        | GovernorHostState::Suspended {
                            resume_desired: true,
                            ..
                        }
                )
            {
                entry.consecutive_failures = 0;
                eligible.push(env_id.clone());
            }
        }
        eligible
    }

    pub(crate) fn on_background_quiesce(&mut self, now_ms: u64, effects: &mut GovernorEffects) {
        if let Some(evicted) = self.slots.on_background_quiesce(self.lifecycle, now_ms) {
            self.apply_eviction(evicted, effects);
        }
    }

    pub(crate) fn tick(&mut self, now_ms: u64, effects: &mut GovernorEffects) -> Vec<String> {
        if let Some(evicted) = self.slots.tick_direct_timer(now_ms) {
            self.apply_eviction(evicted, effects);
        }

        let is_bg = self.is_background_restricted();
        let is_offline = self.connectivity == NetworkConnectivity::Offline;
        let keepalive_interval = self.config.keepalive_interval_ms;

        let mut due_redials = Vec::new();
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
                    if now_ms.saturating_sub(*last_activity_at_ms) < keepalive_interval {
                        self.keepalive_pings_skipped =
                            self.keepalive_pings_skipped.saturating_add(1);
                    } else if entry
                        .last_keepalive_sent_at_ms
                        .is_none_or(|sent| now_ms.saturating_sub(sent) >= keepalive_interval)
                    {
                        entry.last_keepalive_sent_at_ms = Some(now_ms);
                        self.keepalive_pings_sent = self.keepalive_pings_sent.saturating_add(1);
                        effects.commands.push(SupervisorCommand::SendKeepalivePing {
                            environment_id: env_id,
                            socket_id: socket_id.clone(),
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
                    } else if entry.desired && !is_offline {
                        due_redials.push(env_id);
                    }
                }
                GovernorHostState::CircuitOpen {
                    cooldown_until_ms, ..
                } if now_ms >= *cooldown_until_ms => {
                    if is_bg {
                        self.background_redials_suppressed =
                            self.background_redials_suppressed.saturating_add(1);
                    } else if entry.desired && !is_offline {
                        due_redials.push(env_id);
                    }
                }
                _ => {}
            }
        }
        due_redials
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
