//! Link health, what an app that dials on its own reports, and when `tick` is due next.

use super::coordinator::ConnectionSupervisor;
use super::events::{GovernorHostState, NetworkConnectivity};
use super::governor::HostGovernorEntry;
use super::link_health::{LinkHealth, LinkObservation, LinkPhase, RttEstimator, shows_slow_notice};
use super::link_probe::LinkProbe;
use super::types::{
    PEN_OVER_CAP_CLOSE_CODE, PeerReachability, RouteKind, STALE_DIAL_AGE_MS, SupervisorError,
};

/// A host whose sockets the app dials without this supervisor.
#[derive(Debug, Default)]
pub(crate) struct ObservedLink {
    /// The socket whose reports count, with whether it is open.
    current: Option<(String, bool)>,
    /// A newer dial beside an open socket.
    next: Option<String>,
    route_kind: Option<RouteKind>,
    rtt: RttEstimator,
    probed_at_ms: Option<u64>,
    last_inbound_ms: Option<u64>,
    settled_at_ms: u64,
    outage_since_ms: Option<u64>,
    retry_at_ms: Option<u64>,
}

impl ObservedLink {
    fn observe(&mut self, socket_id: &str, observation: LinkObservation, now_ms: u64) {
        let is_current = self.current.as_ref().is_some_and(|(id, _)| id == socket_id);
        let is_open = self.current.as_ref().is_some_and(|(_, open)| *open);
        match observation {
            LinkObservation::Connecting if is_current => {}
            LinkObservation::Connecting if is_open => self.next = Some(socket_id.to_owned()),
            LinkObservation::Connecting => {
                self.current = Some((socket_id.to_owned(), false));
                self.next = None;
                self.retry_at_ms = None;
                self.outage_since_ms.get_or_insert(now_ms);
            }
            LinkObservation::Connected { route_kind, rtt_ms } => {
                // An older socket that connects late: a newer one was named since.
                let known = is_current || self.next.as_deref() == Some(socket_id);
                if !known && self.current.is_some() {
                    return;
                }
                *self = Self {
                    current: Some((socket_id.to_owned(), true)),
                    route_kind: Some(route_kind),
                    last_inbound_ms: Some(now_ms),
                    settled_at_ms: now_ms,
                    ..Self::default()
                };
                if let Some(rtt_ms) = rtt_ms {
                    self.rtt.record(rtt_ms, now_ms);
                }
            }
            LinkObservation::ProbeSent if is_current && is_open => {
                self.probed_at_ms.get_or_insert(now_ms);
            }
            LinkObservation::Answered { rtt_ms } if is_current && is_open => {
                let asked = self.probed_at_ms.take();
                if let Some(rtt_ms) = rtt_ms.or(asked.map(|at| now_ms.saturating_sub(at))) {
                    self.rtt.record(rtt_ms, now_ms);
                }
                if asked.is_some() {
                    self.settled_at_ms = now_ms;
                }
                self.last_inbound_ms = Some(now_ms);
            }
            LinkObservation::Closed { retry_at_ms, .. } if is_current => {
                self.current = self.next.take().map(|id| (id, false));
                self.probed_at_ms = None;
                self.rtt = RttEstimator::default();
                self.retry_at_ms = retry_at_ms;
                self.outage_since_ms.get_or_insert(now_ms);
            }
            LinkObservation::Closed { .. } if self.next.as_deref() == Some(socket_id) => {
                self.next = None;
            }
            LinkObservation::Stopped => *self = Self::default(),
            LinkObservation::ProbeSent
            | LinkObservation::Answered { .. }
            | LinkObservation::Closed { .. } => {}
        }
    }

    /// Time in the background is no time a person waited.
    pub(crate) fn restart_outage(&mut self, now_ms: u64) {
        if let Some(since) = &mut self.outage_since_ms {
            *since = now_ms;
        }
    }
}

/// Where a host's health comes from, before the phase is known to last.
struct Reading<'a> {
    phase: LinkPhase,
    since_ms: u64,
    route_kind: Option<RouteKind>,
    rtt: &'a RttEstimator,
    last_inbound_ms: Option<u64>,
    next_retry_at_ms: Option<u64>,
}

impl ConnectionSupervisor {
    /// Tell the supervisor that the app catches up on what it missed, or that it is done.
    pub fn set_host_syncing(
        &mut self,
        environment_id: &str,
        syncing: bool,
        now_ms: u64,
    ) -> Result<(), SupervisorError> {
        self.observe_time(now_ms);
        self.require_host(environment_id)?;
        let entry = self
            .governor
            .hosts
            .entry(environment_id.to_owned())
            .or_default();
        if syncing {
            entry.syncing_since_ms.get_or_insert(now_ms);
        } else if entry.syncing_since_ms.take().is_some() {
            entry.settled_at_ms = now_ms;
        }
        Ok(())
    }

    /// What the app saw on a socket this supervisor did not dial. Starts nothing. A host that is registered (wanted by
    /// `request_connect`, or with a socket of this supervisor) ignores it. A close with 4430 sets the floor of the data cap,
    /// also for an older socket.
    pub fn report_link_observation(
        &mut self,
        environment_id: &str,
        socket_id: &str,
        observation: LinkObservation,
        now_ms: u64,
    ) -> Result<LinkHealth, SupervisorError> {
        self.observe_time(now_ms);
        self.require_host(environment_id)?;
        if !self.is_registered(environment_id) {
            if let LinkObservation::Closed {
                close_code: Some(PEN_OVER_CAP_CLOSE_CODE),
                ..
            } = observation
            {
                self.governor.record_over_cap(environment_id, now_ms);
            }
            self.observed_links
                .entry(environment_id.to_owned())
                .or_default()
                .observe(socket_id, observation, now_ms);
        }
        self.link_health(environment_id, now_ms)
    }

    pub fn link_health(
        &self,
        environment_id: &str,
        now_ms: u64,
    ) -> Result<LinkHealth, SupervisorError> {
        self.require_host(environment_id)?;
        if let Some(health) = self.own_link_health(environment_id, now_ms) {
            return Ok(health);
        }
        let hub_id = self
            .resolve_effective_home_hub_id()
            .filter(|hub| hub != environment_id);
        if let Some(hub_id) = hub_id
            && let Some(hub) = self.own_link_health(&hub_id, now_ms)
        {
            let unreachable = self.catalog.get(environment_id).is_some_and(|h| {
                matches!(
                    h.reachability,
                    PeerReachability::Unreachable | PeerReachability::Offline
                )
            });
            let phase = if unreachable {
                LinkPhase::Offline
            } else {
                hub.phase
            };
            return Ok(LinkHealth {
                environment_id: environment_id.to_owned(),
                phase,
                route_kind: Some(RouteKind::HubProxy),
                via_hub_id: Some(hub_id),
                show_slow_notice: shows_slow_notice(phase, hub.phase_elapsed_ms),
                dial_blocked_until_ms: self.dial_blocked_until_ms(environment_id, now_ms),
                ..hub
            });
        }
        Ok(self.finish(
            environment_id,
            Reading {
                phase: LinkPhase::Offline,
                since_ms: now_ms,
                route_kind: None,
                rtt: &RttEstimator::default(),
                last_inbound_ms: None,
                next_retry_at_ms: None,
            },
            now_ms,
        ))
    }

    /// Every host of the catalog.
    pub fn all_link_health(&self, now_ms: u64) -> Vec<LinkHealth> {
        self.catalog
            .entries()
            .iter()
            .filter_map(|h| self.link_health(&h.environment_id, now_ms).ok())
            .collect()
    }

    /// When `tick` has something to do next, `now_ms` when it already has. A deadline that a `tick` saw without being able to
    /// act on it is left out until something changes, so a timer on this value never spins. Read it again after every
    /// call that changes the supervisor.
    pub fn next_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        let mut due = self.host_deadlines();
        due.extend(self.governor.slots.direct_timer.map(|t| t.deadline_ms));
        due.extend(self.interest_folder.next_deadline_ms());
        if self.hub_failover_enabled {
            due.extend(self.hub_failover.deadlines_ms());
        }
        due.into_iter()
            .filter(|at| self.ticked_at_ms.is_none_or(|ticked| *at > ticked))
            .map(|at| at.max(now_ms))
            .min()
    }

    fn host_deadlines(&self) -> Vec<u64> {
        let governor = &self.governor;
        if governor.is_background_restricted() {
            return Vec::new();
        }
        let online = governor.can_send();
        let interval = governor.keepalive_interval_ms();
        let mut due = Vec::new();
        for (id, entry) in &governor.hosts {
            if entry.revoked {
                continue;
            }
            let floor = entry.backoff.over_cap_until_ms(0).unwrap_or(0);
            match &entry.state {
                GovernorHostState::Connected {
                    last_activity_at_ms,
                    ..
                } => match &entry.probe {
                    // It ran out and no other dial is left to wait for.
                    Some(LinkProbe {
                        expired_at_ms: Some(at),
                        holds_to_limit: false,
                        ..
                    }) if !self.router.has_racing_sockets(id) => due.push(*at),
                    Some(probe) => {
                        due.extend(probe.deadlines(governor.parallel_replacement && online));
                    }
                    None => due.push(
                        entry
                            .last_keepalive_sent_at_ms
                            .unwrap_or(0)
                            .max(*last_activity_at_ms)
                            .saturating_add(interval),
                    ),
                },
                _ if !online => {}
                GovernorHostState::Connecting { .. } => due.extend(
                    entry
                        .old_path_dial_ms
                        .map(|at| at.saturating_add(STALE_DIAL_AGE_MS)),
                ),
                _ if !entry.desired || !governor.has_free_slot_for(id) => {}
                waiting => {
                    let retry = match waiting {
                        GovernorHostState::Backoff { retry_at_ms, .. } => *retry_at_ms,
                        GovernorHostState::CircuitOpen {
                            cooldown_until_ms, ..
                        } => *cooldown_until_ms,
                        _ => entry.circuit_open_until_ms.unwrap_or(0),
                    };
                    let retry = retry.max(floor);
                    due.push(retry);
                    // At that time no route may be allowed. The end of each cooldown is another chance.
                    due.extend(self.router.cooldown_ends(id).map(|at| at.max(retry)));
                }
            }
        }
        due
    }

    fn require_host(&self, environment_id: &str) -> Result<(), SupervisorError> {
        match self.catalog.get(environment_id) {
            Some(_) => Ok(()),
            None => Err(SupervisorError::MachineNotFound {
                environment_id: environment_id.to_owned(),
            }),
        }
    }

    fn is_registered(&self, environment_id: &str) -> bool {
        self.governor
            .hosts
            .get(environment_id)
            .is_some_and(|e| e.desired)
            || self.router.active_socket_id(environment_id).is_some()
            || self.router.has_racing_sockets(environment_id)
    }

    fn dial_blocked_until_ms(&self, environment_id: &str, now_ms: u64) -> Option<u64> {
        self.governor
            .hosts
            .get(environment_id)?
            .backoff
            .over_cap_until_ms(now_ms)
    }

    /// The health of a host with a socket, or a dial, of its own.
    fn own_link_health(&self, environment_id: &str, now_ms: u64) -> Option<LinkHealth> {
        let reading = if self.is_registered(environment_id) {
            let entry = self.governor.hosts.get(environment_id)?;
            self.read_governed(entry, now_ms)
        } else {
            let link = self.observed_links.get(environment_id)?;
            self.read_observed(link, environment_id, now_ms)?
        };
        Some(self.finish(environment_id, reading, now_ms))
    }

    fn read_governed<'a>(&self, entry: &'a HostGovernorEntry, now_ms: u64) -> Reading<'a> {
        let mut reading = Reading {
            phase: LinkPhase::Reconnecting,
            since_ms: entry.outage_since_ms.unwrap_or(now_ms),
            route_kind: None,
            rtt: &entry.rtt,
            last_inbound_ms: None,
            next_retry_at_ms: None,
        };
        match &entry.state {
            GovernorHostState::Connected {
                route_kind,
                connected_at_ms,
                last_activity_at_ms,
                ..
            } => {
                reading.route_kind = Some(*route_kind);
                reading.last_inbound_ms = Some(*last_activity_at_ms);
                let probe = entry.probe.as_ref().filter(|p| p.is_recovery());
                (reading.phase, reading.since_ms) = if let Some(probe) = probe {
                    let phase = match probe.expired_at_ms {
                        Some(_) => LinkPhase::Reconnecting,
                        None => LinkPhase::Probing,
                    };
                    (phase, probe.sent_at_ms)
                } else if let Some(since) = entry.rtt.degraded_since_ms() {
                    (LinkPhase::Degraded, since)
                } else if let Some(since) = entry.syncing_since_ms {
                    (LinkPhase::Syncing, since)
                } else {
                    (
                        LinkPhase::Connected,
                        entry.settled_at_ms.max(*connected_at_ms),
                    )
                };
                return reading;
            }
            GovernorHostState::Connecting { route_kind, .. } => {
                reading.route_kind = Some(*route_kind);
            }
            GovernorHostState::Backoff { retry_at_ms, .. } => {
                reading.next_retry_at_ms = Some(*retry_at_ms);
            }
            GovernorHostState::CircuitOpen {
                cooldown_until_ms, ..
            } => reading.next_retry_at_ms = Some(*cooldown_until_ms),
            GovernorHostState::Suspended { .. } | GovernorHostState::Disconnected => {}
        }
        self.without_socket(&mut reading, entry.revoked || !entry.desired);
        reading
    }

    fn read_observed<'a>(
        &self,
        link: &'a ObservedLink,
        environment_id: &str,
        now_ms: u64,
    ) -> Option<Reading<'a>> {
        let mut reading = Reading {
            phase: LinkPhase::Connected,
            since_ms: link.settled_at_ms,
            route_kind: link.route_kind,
            rtt: &link.rtt,
            last_inbound_ms: link.last_inbound_ms,
            next_retry_at_ms: None,
        };
        let syncing = self
            .governor
            .hosts
            .get(environment_id)
            .and_then(|e| e.syncing_since_ms);
        if link.current.as_ref().is_some_and(|(_, open)| *open) {
            if let Some(since) = link.probed_at_ms {
                (reading.phase, reading.since_ms) = (LinkPhase::Probing, since);
            } else if let Some(since) = link.rtt.degraded_since_ms() {
                (reading.phase, reading.since_ms) = (LinkPhase::Degraded, since);
            } else if let Some(since) = syncing {
                (reading.phase, reading.since_ms) = (LinkPhase::Syncing, since);
            }
            return Some(reading);
        }
        // Stopped, or nothing reported yet: the host has no link of its own.
        let since_ms = link.outage_since_ms?;
        reading.phase = LinkPhase::Reconnecting;
        reading.since_ms = since_ms;
        reading.next_retry_at_ms = link
            .retry_at_ms
            .max(self.dial_blocked_until_ms(environment_id, now_ms));
        self.without_socket(&mut reading, false);
        Some(reading)
    }

    fn without_socket(&self, reading: &mut Reading<'_>, unwanted: bool) {
        if unwanted {
            reading.phase = LinkPhase::Offline;
        } else if self.governor.is_background_restricted() {
            reading.phase = LinkPhase::Suspended;
        } else if self.governor.connectivity() == NetworkConnectivity::Offline {
            reading.phase = LinkPhase::Offline;
        }
    }

    fn finish(&self, environment_id: &str, reading: Reading<'_>, now_ms: u64) -> LinkHealth {
        let phase_elapsed_ms = now_ms.saturating_sub(reading.since_ms);
        LinkHealth {
            environment_id: environment_id.to_owned(),
            phase: reading.phase,
            route_kind: reading.route_kind,
            via_hub_id: None,
            smoothed_rtt_ms: reading.rtt.smoothed_ms(),
            last_rtt_ms: reading.rtt.last_ms(),
            last_inbound_age_ms: reading.last_inbound_ms.map(|at| now_ms.saturating_sub(at)),
            phase_elapsed_ms,
            next_retry_at_ms: reading.next_retry_at_ms,
            dial_blocked_until_ms: self.dial_blocked_until_ms(environment_id, now_ms),
            show_slow_notice: shows_slow_notice(reading.phase, phase_elapsed_ms),
        }
    }
}
