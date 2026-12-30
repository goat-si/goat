//! Per-host connection governor state machine, active socket cap enforcement, and circuit breaker.

use std::collections::BTreeMap;

use crate::contracts::{AppLifecyclePhase, ClientSurface};

use super::backoff::{BackoffController, DeterministicRng};
use super::events::{
    GovernorHostState, NetworkConnectivity, SocketEvictionReason, SocketRole,
    SubscriptionFreezeReason, SupervisorCommand, SupervisorEvent,
};
use super::governor_slots::{EvictedSlot, SlotGovernor};
use super::link_health::RttEstimator;
use super::link_probe::LinkProbe;
use super::types::{ConnectionStatus, PEN_OVER_CAP_CLOSE_CODE, RouteKind, SupervisorConfig};

#[derive(Debug, Default)]
pub(crate) struct HostGovernorEntry {
    pub(crate) state: GovernorHostState,
    pub(crate) desired: bool,
    pub(crate) revoked: bool,
    pub(crate) consecutive_failures: u32,
    pub(crate) circuit_open_until_ms: Option<u64>,
    pub(crate) last_error: String,
    pub(crate) backoff: BackoffController,
    pub(crate) last_keepalive_sent_at_ms: Option<u64>,
    /// The question this socket has not answered yet.
    pub(crate) probe: Option<LinkProbe>,
    /// Sockets in a row that ended in silence.
    pub(crate) silent_sockets: u32,
    pub(crate) rtt: RttEstimator,
    /// Start of a dial from before the last path change, too young to be replaced at once.
    pub(crate) old_path_dial_ms: Option<u64>,
    /// Since when the host is wanted and has no socket that works.
    pub(crate) outage_since_ms: Option<u64>,
    /// Since when nothing special happens on the connected socket.
    pub(crate) settled_at_ms: u64,
    pub(crate) syncing_since_ms: Option<u64>,
}

/// Parameters for reserving active/racer slots before emitting dial commands.
pub(crate) struct DialReservation<'a> {
    pub(crate) environment_id: &'a str,
    pub(crate) primary_socket_id: &'a str,
    pub(crate) primary_route_kind: RouteKind,
    pub(crate) racer: Option<(&'a str, RouteKind)>,
    pub(crate) is_upgrade_beside_active: bool,
    pub(crate) now_ms: u64,
}

/// Output effects collected from a single governor transition.
#[derive(Debug, Default)]
pub(crate) struct GovernorEffects {
    pub(crate) commands: Vec<SupervisorCommand>,
    pub(crate) events: Vec<SupervisorEvent>,
}

/// Pure connection governor managing per-host lifecycles, socket caps, OPT-4 & OPT-8 policies.
#[derive(Debug)]
pub struct ConnectionGovernor {
    pub(crate) config: SupervisorConfig,
    rng: DeterministicRng,
    pub(crate) hosts: BTreeMap<String, HostGovernorEntry>,
    pub(crate) slots: SlotGovernor,
    pub(crate) lifecycle: AppLifecyclePhase,
    pub(crate) tab_visible: bool,
    pub(crate) surface: ClientSurface,
    pub(crate) connectivity: NetworkConnectivity,
    pub(crate) frozen_reason: Option<SubscriptionFreezeReason>,
    pub(crate) background_redials_suppressed: u64,
    pub(crate) keepalive_pings_skipped: u64,
    pub(crate) keepalive_pings_sent: u64,
    pub(crate) circuit_opens: u64,
    pub(crate) foreground_keepalive: bool,
    pub(crate) parallel_replacement: bool,
}

impl ConnectionGovernor {
    pub fn new(config: SupervisorConfig) -> Self {
        let rng = DeterministicRng::new(config.rng_seed);
        let slots = SlotGovernor::new(config.max_active_sockets);
        Self {
            config,
            rng,
            hosts: BTreeMap::new(),
            slots,
            lifecycle: AppLifecyclePhase::Active,
            tab_visible: true,
            surface: ClientSurface::Workspace,
            connectivity: NetworkConnectivity::Online,
            frozen_reason: None,
            background_redials_suppressed: 0,
            keepalive_pings_skipped: 0,
            keepalive_pings_sent: 0,
            circuit_opens: 0,
            foreground_keepalive: false,
            parallel_replacement: false,
        }
    }

    pub fn lifecycle(&self) -> AppLifecyclePhase {
        self.lifecycle
    }

    pub fn tab_visible(&self) -> bool {
        self.tab_visible
    }

    pub fn surface(&self) -> &ClientSurface {
        &self.surface
    }

    pub fn connectivity(&self) -> NetworkConnectivity {
        self.connectivity
    }

    pub fn subscriptions_frozen(&self) -> bool {
        self.frozen_reason.is_some()
    }

    pub fn frozen_reason(&self) -> Option<SubscriptionFreezeReason> {
        self.frozen_reason
    }

    pub fn is_background_restricted(&self) -> bool {
        matches!(
            self.lifecycle,
            AppLifecyclePhase::Background | AppLifecyclePhase::Resigning
        ) || matches!(self.surface, ClientSurface::Background)
    }

    pub fn active_socket_count(&self) -> u32 {
        self.slots.active_count()
    }

    pub fn host_state(&self, environment_id: &str) -> GovernorHostState {
        self.hosts
            .get(environment_id)
            .map(|h| h.state.clone())
            .unwrap_or_default()
    }

    pub fn is_revoked(&self, environment_id: &str) -> bool {
        self.hosts.get(environment_id).is_some_and(|h| h.revoked)
    }

    pub fn home_host_id(&self) -> Option<&str> {
        self.slots.home_host_id()
    }

    pub fn focused_host_id(&self) -> Option<&str> {
        self.slots.focused_host_id()
    }

    /// Centralized dial & promotion eligibility gate enforcing OPT-4, offline, revocation,
    /// 4430 over-cap floor, and circuit-breaker deadlines across every path.
    pub(crate) fn is_dial_permitted(&self, environment_id: &str, now_ms: u64) -> bool {
        if self.is_background_restricted() || self.connectivity == NetworkConnectivity::Offline {
            return false;
        }
        let Some(entry) = self.hosts.get(environment_id) else {
            return true;
        };
        if entry.revoked {
            return false;
        }
        if entry.backoff.over_cap_until_ms(now_ms).is_some() {
            return false;
        }
        if entry
            .circuit_open_until_ms
            .is_some_and(|until| until > now_ms)
        {
            return false;
        }
        true
    }

    pub(crate) fn set_home_host(
        &mut self,
        environment_id: Option<String>,
        effects: &mut GovernorEffects,
    ) {
        for evicted in self.slots.set_home_host(environment_id) {
            self.apply_eviction(evicted, effects);
        }
    }

    pub(crate) fn focus_host(&mut self, environment_id: Option<String>, now_ms: u64) {
        let is_bg = self.is_background_restricted();
        self.slots
            .focus_host(environment_id, self.lifecycle, is_bg, now_ms);
    }

    pub(crate) fn record_over_cap(&mut self, environment_id: &str, now_ms: u64) -> u64 {
        let entry = self.hosts.entry(environment_id.to_owned()).or_default();
        entry.backoff.record_over_cap(now_ms, None)
    }

    pub(crate) fn release_socket(
        &mut self,
        environment_id: &str,
        socket_id: &str,
    ) -> Option<SupervisorEvent> {
        self.slots.release_socket(environment_id, socket_id);
        if let Some((surviving_id, surviving_kind)) = self.slots.primary_slot_socket(environment_id)
            && let Some(entry) = self.hosts.get_mut(environment_id)
            && let GovernorHostState::Connecting {
                socket_id: ref mut cur_id,
                route_kind: ref mut cur_kind,
                ..
            } = entry.state
            && *cur_id == socket_id
        {
            *cur_id = surviving_id;
            *cur_kind = surviving_kind;
            return Some(SupervisorEvent::HostStateChanged {
                environment_id: environment_id.to_owned(),
                state: entry.state.clone(),
                status: ConnectionStatus::Connecting,
            });
        }
        None
    }

    pub(crate) fn mark_connect_desired(
        &mut self,
        environment_id: &str,
        now_ms: u64,
        effects: &mut GovernorEffects,
    ) -> bool {
        let is_bg = self.is_background_restricted();
        let is_offline = self.connectivity == NetworkConnectivity::Offline;
        let entry = self.hosts.entry(environment_id.to_owned()).or_default();
        if entry.revoked {
            return false;
        }
        entry.desired = true;
        if !matches!(entry.state, GovernorHostState::Connected { .. }) {
            entry.outage_since_ms.get_or_insert(now_ms);
        }

        if is_bg {
            self.background_redials_suppressed =
                self.background_redials_suppressed.saturating_add(1);
            // Preserve an active live socket rather than overwriting Connected with Suspended.
            if !matches!(entry.state, GovernorHostState::Connected { .. }) {
                let suspended = GovernorHostState::Suspended {
                    resume_desired: true,
                    suspended_at_ms: now_ms,
                };
                if entry.state != suspended {
                    entry.state = suspended.clone();
                    effects.events.push(SupervisorEvent::HostStateChanged {
                        environment_id: environment_id.to_owned(),
                        state: suspended,
                        status: ConnectionStatus::Suspended,
                    });
                }
            }
            return false;
        }

        if is_offline {
            return false;
        }

        // Enforce active 4430 over-cap or circuit cooldown even on explicit connect requests.
        if let Some(until) = entry.circuit_open_until_ms
            && until > now_ms
        {
            return false;
        }
        if let Some(until) = entry.backoff.over_cap_until_ms(now_ms) {
            // Preserve live incumbent Connected state when rejecting an additional upgrade dial under 4430.
            if !matches!(
                entry.state,
                GovernorHostState::Connected { .. } | GovernorHostState::Backoff { .. }
            ) {
                let backoff = GovernorHostState::Backoff {
                    attempt: entry.backoff.attempt(),
                    retry_at_ms: until,
                    last_error: "ERR_PEN_OVER_CAP".into(),
                };
                entry.state = backoff.clone();
                effects.events.push(SupervisorEvent::HostStateChanged {
                    environment_id: environment_id.to_owned(),
                    state: backoff,
                    status: ConnectionStatus::Reconnecting,
                });
            }
            return false;
        }

        true
    }

    pub(crate) fn reserve_and_enter_connecting(
        &mut self,
        req: DialReservation<'_>,
        effects: &mut GovernorEffects,
    ) -> SocketRole {
        let (role, evicted) = self.slots.reserve_for_dial(
            req.environment_id,
            req.primary_socket_id,
            req.primary_route_kind,
            req.racer,
            req.is_upgrade_beside_active,
        );
        for ev in evicted {
            self.apply_eviction(ev, effects);
        }
        if !req.is_upgrade_beside_active {
            let entry = self.hosts.entry(req.environment_id.to_owned()).or_default();
            let attempt = entry.backoff.attempt().saturating_add(1);
            let next_state = GovernorHostState::Connecting {
                attempt,
                socket_id: req.primary_socket_id.to_owned(),
                route_kind: req.primary_route_kind,
                started_at_ms: req.now_ms,
            };
            entry.state = next_state.clone();
            effects.events.push(SupervisorEvent::HostStateChanged {
                environment_id: req.environment_id.to_owned(),
                state: next_state,
                status: ConnectionStatus::Connecting,
            });
        }
        role
    }

    pub(crate) fn on_connected(
        &mut self,
        environment_id: &str,
        socket_id: &str,
        route_id: &str,
        route_kind: RouteKind,
        now_ms: u64,
        effects: &mut GovernorEffects,
    ) {
        for ev in self.slots.confirm_connected(
            environment_id,
            socket_id,
            route_kind,
            self.lifecycle,
            now_ms,
        ) {
            self.apply_eviction(ev, effects);
        }
        let entry = self.hosts.entry(environment_id.to_owned()).or_default();
        entry.consecutive_failures = 0;
        entry.circuit_open_until_ms = None;
        entry.backoff.on_connected(now_ms);
        entry.last_keepalive_sent_at_ms = None;
        entry.probe = None;
        entry.rtt = RttEstimator::default();
        entry.old_path_dial_ms = None;
        entry.outage_since_ms = None;
        entry.settled_at_ms = now_ms;
        let next_state = GovernorHostState::Connected {
            socket_id: socket_id.to_owned(),
            route_id: route_id.to_owned(),
            route_kind,
            connected_at_ms: now_ms,
            last_activity_at_ms: now_ms,
        };
        entry.state = next_state.clone();
        effects.events.push(SupervisorEvent::HostStateChanged {
            environment_id: environment_id.to_owned(),
            state: next_state,
            status: ConnectionStatus::Connected,
        });
    }

    pub(crate) fn on_activity(&mut self, environment_id: &str, socket_id: &str, now_ms: u64) {
        let is_bg = self.is_background_restricted();
        let mut effective_now_ms = now_ms;
        if let Some(entry) = self.hosts.get_mut(environment_id)
            && let GovernorHostState::Connected {
                socket_id: active,
                last_activity_at_ms,
                ..
            } = &mut entry.state
            && active == socket_id
        {
            *last_activity_at_ms = (*last_activity_at_ms).max(now_ms);
            effective_now_ms = *last_activity_at_ms;
            if entry.probe.as_mut().is_some_and(|p| p.on_activity(now_ms)) {
                entry.probe = None;
                entry.silent_sockets = 0;
            }
        }
        self.slots.touch_direct_idle(
            environment_id,
            socket_id,
            self.lifecycle,
            is_bg,
            effective_now_ms,
        );
    }

    pub(crate) fn on_disconnect_requested(
        &mut self,
        environment_id: &str,
        effects: &mut GovernorEffects,
    ) {
        self.slots.clear_host(environment_id);
        let entry = self.hosts.entry(environment_id.to_owned()).or_default();
        entry.desired = false;
        entry.consecutive_failures = 0;
        entry.circuit_open_until_ms = None;
        entry.probe = None;
        entry.outage_since_ms = None;
        entry.syncing_since_ms = None;
        if !matches!(entry.state, GovernorHostState::Disconnected) {
            entry.state = GovernorHostState::Disconnected;
            let status = entry.state.to_connection_status(entry.revoked);
            effects.events.push(SupervisorEvent::HostStateChanged {
                environment_id: environment_id.to_owned(),
                state: GovernorHostState::Disconnected,
                status,
            });
        }
    }

    pub(crate) fn on_host_revoked(&mut self, environment_id: &str, effects: &mut GovernorEffects) {
        self.slots.clear_host(environment_id);
        let entry = self.hosts.entry(environment_id.to_owned()).or_default();
        entry.desired = false;
        entry.revoked = true;
        entry.circuit_open_until_ms = None;
        entry.probe = None;
        entry.state = GovernorHostState::Disconnected;
        effects.events.push(SupervisorEvent::HostStateChanged {
            environment_id: environment_id.to_owned(),
            state: GovernorHostState::Disconnected,
            status: ConnectionStatus::Revoked,
        });
    }

    pub(crate) fn remove_host(&mut self, environment_id: &str, effects: &mut GovernorEffects) {
        for ev in self.slots.remove_host(environment_id) {
            self.apply_eviction(ev, effects);
        }
        self.hosts.remove(environment_id);
    }

    pub(crate) fn can_fast_failover(
        &self,
        environment_id: &str,
        close_code: Option<u16>,
        now_ms: u64,
    ) -> bool {
        if close_code == Some(PEN_OVER_CAP_CLOSE_CODE)
            || !self.is_dial_permitted(environment_id, now_ms)
        {
            return false;
        }
        let Some(entry) = self.hosts.get(environment_id) else {
            return false;
        };
        entry.desired
            && entry.consecutive_failures.saturating_add(1) < self.config.circuit_failure_threshold
    }

    pub(crate) fn record_fast_failover_drop(&mut self, environment_id: &str, now_ms: u64) {
        self.slots.clear_host(environment_id);
        let entry = self.hosts.entry(environment_id.to_owned()).or_default();
        entry.probe = None;
        entry.syncing_since_ms = None;
        entry.outage_since_ms.get_or_insert(now_ms);
        entry.backoff.on_disconnected(now_ms);
        entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
    }

    pub(crate) fn on_transport_failure(
        &mut self,
        environment_id: &str,
        close_code: Option<u16>,
        reason: String,
        now_ms: u64,
        effects: &mut GovernorEffects,
    ) {
        self.slots.clear_host(environment_id);
        let is_bg = self.is_background_restricted();
        let threshold = self.config.circuit_failure_threshold;
        let circuit_cooldown = self.config.circuit_cooldown_ms;
        let sample = self.rng.next_unit_f64();
        let safe_reason = sanitize_diagnostic_reason(&reason, close_code);

        let entry = self.hosts.entry(environment_id.to_owned()).or_default();
        entry.probe = None;
        entry.syncing_since_ms = None;
        entry.outage_since_ms.get_or_insert(now_ms);
        entry.backoff.on_disconnected(now_ms);
        if close_code == Some(PEN_OVER_CAP_CLOSE_CODE) {
            entry.backoff.record_over_cap(now_ms, None);
        }
        entry.last_error = safe_reason.clone();

        if entry.revoked || !entry.desired {
            entry.state = GovernorHostState::Disconnected;
            let status = entry.state.to_connection_status(entry.revoked);
            effects.events.push(SupervisorEvent::HostStateChanged {
                environment_id: environment_id.to_owned(),
                state: GovernorHostState::Disconnected,
                status,
            });
            return;
        }

        if is_bg {
            self.background_redials_suppressed =
                self.background_redials_suppressed.saturating_add(1);
            let suspended = GovernorHostState::Suspended {
                resume_desired: true,
                suspended_at_ms: now_ms,
            };
            entry.state = suspended.clone();
            effects.events.push(SupervisorEvent::HostStateChanged {
                environment_id: environment_id.to_owned(),
                state: suspended,
                status: ConnectionStatus::Suspended,
            });
            return;
        }

        entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
        if entry.consecutive_failures >= threshold {
            self.circuit_opens = self.circuit_opens.saturating_add(1);
            let escalated_cooldown = compute_circuit_cooldown_ms(
                circuit_cooldown,
                entry.consecutive_failures,
                threshold,
                sample,
            );
            let until = now_ms.saturating_add(escalated_cooldown);
            let until = entry
                .backoff
                .over_cap_until_ms(now_ms)
                .map_or(until, |cap| cap.max(until));
            entry.circuit_open_until_ms = Some(until);
            let next_state = GovernorHostState::CircuitOpen {
                opened_at_ms: now_ms,
                cooldown_until_ms: until,
                consecutive_failures: entry.consecutive_failures,
                reason: safe_reason,
            };
            entry.state = next_state.clone();
            effects.events.push(SupervisorEvent::HostStateChanged {
                environment_id: environment_id.to_owned(),
                state: next_state,
                status: ConnectionStatus::Reconnecting,
            });
            return;
        }

        let delay_ms = entry.backoff.next_delay_ms(now_ms, sample);
        let next_state = GovernorHostState::Backoff {
            attempt: entry.backoff.attempt(),
            retry_at_ms: now_ms.saturating_add(delay_ms),
            last_error: safe_reason,
        };
        entry.state = next_state.clone();
        effects.events.push(SupervisorEvent::HostStateChanged {
            environment_id: environment_id.to_owned(),
            state: next_state,
            status: ConnectionStatus::Reconnecting,
        });
    }

    pub(crate) fn apply_eviction(&mut self, evicted: EvictedSlot, effects: &mut GovernorEffects) {
        let EvictedSlot {
            slot,
            reason,
            racer_only,
        } = evicted;
        effects.events.push(SupervisorEvent::SocketEvicted {
            environment_id: slot.environment_id.clone(),
            socket_id: slot.socket_id.clone(),
            role: slot.role,
            reason,
        });
        effects.commands.push(SupervisorCommand::CloseSocket {
            environment_id: slot.environment_id.clone(),
            socket_id: slot.socket_id,
            reason,
        });
        if racer_only {
            return;
        }
        if let Some(entry) = self.hosts.get_mut(&slot.environment_id) {
            // Only Background eviction preserves resume demand; replaced/idle/switch-grace
            // evictees must NOT resurrect on resume and displace active peers.
            if !matches!(reason, SocketEvictionReason::Background) {
                entry.desired = false;
            }
            entry.probe = None;
            entry.state = GovernorHostState::Disconnected;
            let status = entry.state.to_connection_status(entry.revoked);
            effects.events.push(SupervisorEvent::HostStateChanged {
                environment_id: slot.environment_id,
                state: GovernorHostState::Disconnected,
                status,
            });
        }
    }
}

/// Bounded exponential escalation (1x -> 2x -> 4x) with deterministic 0..25% jitter
/// for repeated `CircuitOpen` trips on persistently unreachable hosts.
fn compute_circuit_cooldown_ms(
    base_ms: u64,
    consecutive_failures: u32,
    threshold: u32,
    unit_sample: f64,
) -> u64 {
    let extra_trips = consecutive_failures.saturating_sub(threshold).min(2);
    let scaled = base_ms.saturating_mul(1u64 << extra_trips);
    let clamped = if unit_sample.is_finite() {
        unit_sample.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let jitter = ((scaled as f64) * 0.25 * clamped).floor() as u64;
    scaled.saturating_add(jitter)
}

fn sanitize_diagnostic_reason(raw: &str, close_code: Option<u16>) -> String {
    if close_code == Some(PEN_OVER_CAP_CLOSE_CODE) {
        return "ERR_PEN_OVER_CAP".into();
    }
    match raw.trim().to_ascii_lowercase().as_str() {
        "timeout" | "lan timeout" | "connect_timeout" => "timeout".into(),
        "refused" | "connection_refused" => "refused".into(),
        "host_unreachable" | "host-unreachable" => "host_unreachable".into(),
        "os killed" | "os_killed" => "os_killed".into(),
        "lan drop" | "lan lost" | "lan_drop" => "lan_drop".into(),
        "network_error" | "network" => "network_error".into(),
        "err_pen_over_cap" => "ERR_PEN_OVER_CAP".into(),
        _ => "transport_closed".into(),
    }
}
