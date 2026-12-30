//! Return to the foreground and change of the network path: ask every connected socket whether it still answers, drop
//! what belongs to the old path and dial what waits, in the same call.

use crate::contracts::AppLifecyclePhase;

use super::coordinator::ConnectionSupervisor;
use super::events::{
    GovernorHostState, NetworkConnectivity, SocketEventDisposition, SocketEvictionReason,
    SupervisorCommand, SupervisorEvent,
};
use super::governor::{ConnectionGovernor, GovernorEffects, HostGovernorEntry};
use super::link_health::LinkRecoveryReport;
use super::link_probe::{LinkProbe, ProbeKind};
use super::types::{
    ConnectionStatus, KEEPALIVE_FOREGROUND_INTERVAL_MS, PARALLEL_REPLACEMENT_DELAY_MS,
    PEN_BUSY_CLOSE_CODE, PEN_OVER_CAP_CLOSE_CODE, PROBE_ANSWER_MAX_MS, PROBE_ANSWER_MIN_MS,
    PROBE_ANSWER_REPEATED_MAX_MS, RoutePreference, STALE_DIAL_AGE_MS,
};

impl HostGovernorEntry {
    /// How long an answer may take: three round trips, doubled for each socket in a row that ended in silence.
    pub(crate) fn answer_time_ms(&self) -> u64 {
        let base = self
            .rtt
            .smoothed_ms()
            .unwrap_or(0)
            .saturating_mul(3)
            .clamp(PROBE_ANSWER_MIN_MS, PROBE_ANSWER_MAX_MS);
        let doubled = base << self.silent_sockets.min(4);
        doubled.min(PROBE_ANSWER_REPEATED_MAX_MS)
    }
}

impl ConnectionGovernor {
    fn is_in_front(&self) -> bool {
        self.lifecycle == AppLifecyclePhase::Active
            && self.tab_visible
            && !self.is_background_restricted()
    }

    pub(crate) fn is_keepalive_quick(&self) -> bool {
        self.foreground_keepalive && self.is_in_front()
    }

    /// Silence before a ping. A shorter configured interval wins.
    pub(crate) fn keepalive_interval_ms(&self) -> u64 {
        let configured = self.config.keepalive_interval_ms;
        if self.is_keepalive_quick() {
            configured.min(KEEPALIVE_FOREGROUND_INTERVAL_MS)
        } else {
            configured
        }
    }

    pub(crate) fn can_send(&self) -> bool {
        !self.is_background_restricted() && self.connectivity != NetworkConnectivity::Offline
    }

    /// Whether the host's socket is under a check after a wake or a path change.
    pub(crate) fn is_suspect(&self, environment_id: &str) -> bool {
        self.hosts
            .get(environment_id)
            .and_then(|e| e.probe.as_ref())
            .is_some_and(LinkProbe::is_recovery)
    }

    pub(crate) fn record_rtt(&mut self, environment_id: &str, rtt_ms: u64, now_ms: u64) {
        if let Some(entry) = self.hosts.get_mut(environment_id) {
            entry.rtt.record(rtt_ms, now_ms);
        }
    }

    pub(crate) fn forget_silence(&mut self) {
        for entry in self.hosts.values_mut() {
            entry.silent_sockets = 0;
        }
    }

    /// Puts every connected socket under a recovery probe. Returns how many are.
    fn begin_recovery(
        &mut self,
        path_changed: bool,
        now_ms: u64,
        effects: &mut GovernorEffects,
    ) -> u32 {
        if !self.can_send() {
            return 0;
        }
        let mut probed = 0;
        for (env_id, entry) in &mut self.hosts {
            let GovernorHostState::Connected { socket_id, .. } = &entry.state else {
                continue;
            };
            if entry.revoked {
                continue;
            }
            probed += 1;
            let old = entry.probe.take();
            let answer_due_ms = old.as_ref().and_then(|p| p.inherited_answer_due_ms(now_ms));
            // A probe whose time is over by now belongs to a phone that slept: it asks again.
            let running = old.filter(|p| p.expired_at_ms.is_none() && p.slow_due_ms() > now_ms);
            if let Some(mut probe) = running.clone().filter(LinkProbe::is_recovery) {
                if path_changed {
                    probe.on_path_changed(now_ms);
                    // The answer to the question of the old path proves nothing about this one.
                    if probe.asked_at_ms < now_ms {
                        probe.asked_at_ms = now_ms;
                        effects.commands.push(SupervisorCommand::ProbeSocket {
                            environment_id: env_id.clone(),
                            socket_id: socket_id.clone(),
                        });
                    }
                }
                entry.probe = Some(probe);
                continue;
            }
            let answer = entry.answer_time_ms();
            let mut probe = LinkProbe::new(ProbeKind::Recovery, now_ms, Some(answer));
            probe.answer_due_ms = answer_due_ms.unwrap_or(probe.answer_due_ms);
            if path_changed {
                probe.on_path_changed(now_ms);
            }
            // A ping that just left still counts after a wake, not after a path change.
            let resend_after_ms = if path_changed {
                0
            } else {
                PARALLEL_REPLACEMENT_DELAY_MS
            };
            let asked = running.is_some_and(|old| probe.take_over(&old, resend_after_ms));
            if !asked {
                effects.commands.push(SupervisorCommand::ProbeSocket {
                    environment_id: env_id.clone(),
                    socket_id: socket_id.clone(),
                });
            }
            entry.probe = Some(probe);
        }
        probed
    }

    /// Closes a socket that did not answer and schedules the next dial.
    pub(crate) fn close_silent_socket(
        &mut self,
        environment_id: &str,
        socket_id: String,
        now_ms: u64,
        effects: &mut GovernorEffects,
    ) {
        let role = self.slots.slot_role_for(environment_id, &socket_id);
        effects.events.push(SupervisorEvent::SocketEvicted {
            environment_id: environment_id.to_owned(),
            socket_id: socket_id.clone(),
            role,
            reason: SocketEvictionReason::KeepaliveTimeout,
        });
        effects.commands.push(SupervisorCommand::CloseSocket {
            environment_id: environment_id.to_owned(),
            socket_id,
            reason: SocketEvictionReason::KeepaliveTimeout,
        });
        if let Some(entry) = self.hosts.get_mut(environment_id) {
            entry.last_keepalive_sent_at_ms = None;
            entry.silent_sockets = entry.silent_sockets.saturating_add(1);
        }
        self.on_transport_failure(environment_id, None, "timeout".into(), now_ms, effects);
    }

    /// Whether `environment_id` still dials the socket it started at `started_at_ms`.
    fn dial_started_at(&self, environment_id: &str) -> Option<u64> {
        match self.hosts.get(environment_id)?.state {
            GovernorHostState::Connecting { started_at_ms, .. } => Some(started_at_ms),
            _ => None,
        }
    }

    fn dialing_hosts(&self) -> Vec<String> {
        self.hosts
            .iter()
            .filter(|(_, e)| matches!(e.state, GovernorHostState::Connecting { .. }))
            .map(|(id, _)| id.clone())
            .collect()
    }

    fn probe_mut(&mut self, environment_id: &str) -> Option<&mut LinkProbe> {
        self.hosts.get_mut(environment_id)?.probe.as_mut()
    }
}

impl ConnectionSupervisor {
    /// While the app is active and visible: a ping after [`KEEPALIVE_FOREGROUND_INTERVAL_MS`] of silence, and a wait
    /// that follows the link. Off by default.
    pub fn set_foreground_keepalive_enabled(&mut self, enabled: bool, now_ms: u64) {
        self.observe_time(now_ms);
        self.ticked_at_ms = None;
        self.governor.foreground_keepalive = enabled;
    }

    /// Queue a second dial beside a socket that does not answer after a wake or a path change. Only for an app that
    /// dials every `DialSocket` and can hold two sockets of one host. Off by default.
    pub fn set_parallel_replacement_enabled(&mut self, enabled: bool, now_ms: u64) {
        self.observe_time(now_ms);
        self.ticked_at_ms = None;
        self.governor.parallel_replacement = enabled;
    }

    /// The app came to the front. Sets the lifecycle to Active, asks every connected socket for an answer and dials what
    /// waits, whatever its backoff or circuit says. The relay's data cap (4430) still holds.
    pub fn on_foreground_wake(&mut self, now_ms: u64) -> LinkRecoveryReport {
        let dialing = self.governor.dialing_hosts();
        self.set_lifecycle_phase(AppLifecyclePhase::Active, now_ms);
        self.recover(false, dialing, now_ms)
    }

    /// A usable network path exists and is another one than before. As a wake, and dials of the old path are replaced. In
    /// the background it only resets what holds back the next dial.
    pub fn on_network_path_change(&mut self, now_ms: u64) -> LinkRecoveryReport {
        let dialing = self.governor.dialing_hosts();
        self.governor.forget_silence();
        self.set_network_connectivity(NetworkConnectivity::Online, now_ms);
        self.recover(true, dialing, now_ms)
    }

    fn recover(
        &mut self,
        path_changed: bool,
        dialing: Vec<String>,
        now_ms: u64,
    ) -> LinkRecoveryReport {
        self.on_network_path_changed(now_ms);
        let hosts_redialed = self
            .governor
            .dialing_hosts()
            .iter()
            .filter(|id| !dialing.contains(id))
            .count();
        let mut report = LinkRecoveryReport {
            hosts_redialed: u32::try_from(hosts_redialed).unwrap_or(u32::MAX),
            ..LinkRecoveryReport::default()
        };
        if path_changed && self.governor.can_send() {
            for environment_id in &dialing {
                report.dials_restarted += u32::from(self.leave_old_path(environment_id, now_ms));
            }
            self.withdraw_old_replacements(now_ms);
        }
        let mut effects = GovernorEffects::default();
        report.sockets_probed = self
            .governor
            .begin_recovery(path_changed, now_ms, &mut effects);
        self.absorb_effects(effects);
        self.start_replacements(now_ms);
        self.ticked_at_ms = None;
        report
    }

    /// Replaces a dial that began on the old path, or marks a young one for `tick`: a burst of path changes then restarts
    /// it once per [`STALE_DIAL_AGE_MS`]. True when it was replaced now.
    fn leave_old_path(&mut self, environment_id: &str, now_ms: u64) -> bool {
        let Some(started_at_ms) = self.governor.dial_started_at(environment_id) else {
            return false;
        };
        // Checked before the old dial is cancelled: with the data cap reached no other dial could start.
        if started_at_ms >= now_ms || !self.governor.is_dial_permitted(environment_id, now_ms) {
            return false;
        }
        if now_ms - started_at_ms >= STALE_DIAL_AGE_MS {
            return self
                .launch_race_for_host(environment_id, Vec::new(), now_ms)
                .is_ok_and(|ids| !ids.is_empty());
        }
        if let Some(entry) = self.governor.hosts.get_mut(environment_id) {
            entry.old_path_dial_ms = Some(started_at_ms);
        }
        false
    }

    /// Replaces the dials [`Self::leave_old_path`] marked, once they are old enough and still the same.
    pub(crate) fn replace_marked_dials(&mut self, now_ms: u64) {
        let due: Vec<(String, u64)> = self
            .governor
            .hosts
            .iter()
            .filter_map(|(id, e)| Some((id.clone(), e.old_path_dial_ms?)))
            .filter(|(_, started)| now_ms >= started.saturating_add(STALE_DIAL_AGE_MS))
            .collect();
        for (environment_id, started_at_ms) in due {
            if let Some(entry) = self.governor.hosts.get_mut(&environment_id) {
                entry.old_path_dial_ms = None;
            }
            if self.governor.dial_started_at(&environment_id) == Some(started_at_ms) {
                self.leave_old_path(&environment_id, now_ms);
            }
        }
    }

    /// A replacement that was dialed on the old path makes room for one on the new path.
    fn withdraw_old_replacements(&mut self, now_ms: u64) {
        let old: Vec<String> = self
            .governor
            .hosts
            .iter()
            .filter(|(_, e)| {
                e.probe
                    .as_ref()
                    .and_then(|p| p.replacement.as_ref())
                    .is_some_and(|(_, started)| {
                        now_ms.saturating_sub(*started) >= STALE_DIAL_AGE_MS
                    })
            })
            .map(|(id, _)| id.clone())
            .collect();
        for environment_id in old {
            if let Some((socket_id, _)) = self
                .governor
                .probe_mut(&environment_id)
                .and_then(|p| p.replacement.take())
            {
                self.withdraw_dial(&environment_id, &socket_id, SocketEvictionReason::Replaced);
            }
        }
    }

    /// Queues the dials that are due beside sockets that do not answer.
    pub(crate) fn start_replacements(&mut self, now_ms: u64) {
        if !self.governor.parallel_replacement || !self.governor.can_send() {
            return;
        }
        let due: Vec<String> = self
            .governor
            .hosts
            .iter()
            .filter(|(_, e)| {
                e.probe
                    .as_ref()
                    .and_then(LinkProbe::replacement_due_ms)
                    .is_some_and(|at| now_ms >= at)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for environment_id in due {
            if self.governor.slots.has_racer_slot()
                || self.router.has_racing_sockets(&environment_id)
                || !self.governor.is_dial_permitted(&environment_id, now_ms)
            {
                continue;
            }
            let preference = self
                .catalog
                .get(&environment_id)
                .map_or(RoutePreference::Auto, |h| h.route_preference);
            let Some(leg) = self
                .router
                .plan_replacement(&environment_id, preference, now_ms)
            else {
                continue;
            };
            if let Some(probe) = self.governor.probe_mut(&environment_id) {
                probe.mark_replacement(leg.socket_id.clone(), now_ms);
            }
            self.emit_dial_legs(&environment_id, vec![leg], true, now_ms);
        }
    }

    fn withdraw_dial(
        &mut self,
        environment_id: &str,
        socket_id: &str,
        reason: SocketEvictionReason,
    ) {
        if self
            .router
            .withdraw_racing_socket(environment_id, socket_id)
        {
            self.release_governor_socket(environment_id, socket_id);
            self.cancel_or_close_socket(environment_id, socket_id, reason);
            self.ticked_at_ms = None;
        }
    }

    /// A dial beside a suspect socket failed. The socket keeps the rest of its time; when that is over it closes now, unless
    /// no other dial could do better at the moment (a node without a free slot, the data cap).
    pub(crate) fn on_racer_failed(
        &mut self,
        environment_id: &str,
        racer_id: &str,
        close_code: Option<u16>,
        now_ms: u64,
    ) {
        let others = self.router.has_racing_sockets(environment_id);
        let Some(probe) = self.governor.probe_mut(environment_id) else {
            return;
        };
        if probe
            .replacement
            .as_ref()
            .is_some_and(|(id, _)| id == racer_id)
        {
            probe.replacement = None;
        }
        if others || probe.expired_at_ms.is_none() {
            return;
        }
        if matches!(
            close_code,
            Some(PEN_BUSY_CLOSE_CODE | PEN_OVER_CAP_CLOSE_CODE)
        ) {
            probe.holds_to_limit = true;
            return;
        }
        let Some(socket_id) = self
            .router
            .active_socket_id(environment_id)
            .map(str::to_owned)
        else {
            return;
        };
        let mut effects = GovernorEffects::default();
        self.governor
            .close_silent_socket(environment_id, socket_id, now_ms, &mut effects);
        self.absorb_effects(effects);
    }

    /// The suspect socket closed first (a node closes a phone's oldest session with 4409 when the new one takes the last
    /// slot): the dial that is on its way carries on as the host's only one.
    pub(crate) fn hand_over_to_racer(
        &mut self,
        environment_id: &str,
        closed_socket_id: &str,
        now_ms: u64,
    ) -> bool {
        let enabled = self.catalog.get(environment_id).is_some_and(|h| h.enabled);
        if !enabled
            || !self.router.has_racing_sockets(environment_id)
            || !self.governor.is_dial_permitted(environment_id, now_ms)
        {
            return false;
        }
        self.governor
            .slots
            .release_socket(environment_id, closed_socket_id);
        let Some((socket_id, route_kind)) = self.governor.slots.primary_slot_socket(environment_id)
        else {
            return false;
        };
        let Some(entry) = self.governor.hosts.get_mut(environment_id) else {
            return false;
        };
        let started_at_ms = entry
            .probe
            .take()
            .and_then(|p| p.replacement)
            .filter(|(id, _)| *id == socket_id)
            .map_or(now_ms, |(_, started)| started);
        entry.syncing_since_ms = None;
        entry.outage_since_ms.get_or_insert(now_ms);
        entry.backoff.on_disconnected(now_ms);
        entry.state = GovernorHostState::Connecting {
            attempt: entry.backoff.attempt().saturating_add(1),
            socket_id,
            route_kind,
            started_at_ms,
        };
        let event = SupervisorEvent::HostStateChanged {
            environment_id: environment_id.to_owned(),
            state: entry.state.clone(),
            status: ConnectionStatus::Connecting,
        };
        self.events.push(event);
        self.sync_hub_failover_host_state(environment_id, now_ms);
        true
    }

    /// The last byte on `socket_id` came `idle_ms` ago, and whether much that was sent is still unanswered. Call it before
    /// `tick` at a deadline: a socket closes early only when no byte came either.
    pub fn on_inbound_progress(
        &mut self,
        environment_id: &str,
        socket_id: &str,
        idle_ms: u64,
        uplink_busy: bool,
        now_ms: u64,
    ) -> SocketEventDisposition {
        self.observe_time(now_ms);
        if !self.is_live_socket(environment_id, socket_id) {
            return SocketEventDisposition::StaleDropped;
        }
        let last_byte_ms = now_ms.saturating_sub(idle_ms);
        if let Some(entry) = self.governor.hosts.get_mut(environment_id) {
            if let GovernorHostState::Connected {
                last_activity_at_ms,
                ..
            } = &mut entry.state
            {
                *last_activity_at_ms = (*last_activity_at_ms).max(last_byte_ms);
            }
            if let Some(probe) = &mut entry.probe {
                let was_over = probe.has_run_out(now_ms);
                probe.on_progress(last_byte_ms, uplink_busy, now_ms);
                if !was_over && probe.has_run_out(now_ms) {
                    // A tick at this deadline did not know it yet.
                    self.ticked_at_ms = None;
                }
            }
        }
        SocketEventDisposition::Applied
    }

    /// The host answered on `socket_id` (`client_pong`, or the answer to a question of the app). The only thing that ends a
    /// probe after a wake or a path change.
    pub fn on_keepalive_pong(
        &mut self,
        environment_id: &str,
        socket_id: &str,
        now_ms: u64,
    ) -> SocketEventDisposition {
        self.observe_time(now_ms);
        if !self.is_live_socket(environment_id, socket_id) {
            return SocketEventDisposition::StaleDropped;
        }
        let mut withdrawn = None;
        if let Some(entry) = self.governor.hosts.get_mut(environment_id) {
            if let GovernorHostState::Connected {
                last_activity_at_ms,
                ..
            } = &mut entry.state
            {
                *last_activity_at_ms = (*last_activity_at_ms).max(now_ms);
            }
            if let Some(probe) = entry.probe.take_if(|p| now_ms >= p.asked_at_ms) {
                entry
                    .rtt
                    .record(now_ms.saturating_sub(probe.asked_at_ms), now_ms);
                entry.silent_sockets = 0;
                if probe.is_recovery() {
                    entry.settled_at_ms = now_ms;
                }
                withdrawn = probe.replacement;
            }
        }
        if let Some((replacement, _)) = withdrawn {
            self.withdraw_dial(environment_id, &replacement, SocketEvictionReason::RaceLost);
        }
        SocketEventDisposition::Applied
    }

    fn is_live_socket(&mut self, environment_id: &str, socket_id: &str) -> bool {
        let live = self.router.is_active_socket(environment_id, socket_id);
        if !live {
            self.stale_socket_events_dropped = self.stale_socket_events_dropped.saturating_add(1);
        }
        live
    }
}
