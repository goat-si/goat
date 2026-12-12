//! Relay traffic, connection paths, drain state and machine telemetry.

use super::*;

impl PenLinks {
    /// Record inbound/outbound traffic bytes for a Pen node, optionally noting a locally confirmed
    /// active relay URL (never overrides a link whose local path is already confirmed direct).
    pub fn record_relay_traffic(
        &self,
        pen_node_id: &str,
        bytes_in: u64,
        bytes_out: u64,
        relay_url: Option<String>,
    ) {
        let mut map = self
            .relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let entry = map.entry(pen_node_id.to_owned()).or_default();
        entry.bytes_in = entry.bytes_in.saturating_add(bytes_in);
        entry.bytes_out = entry.bytes_out.saturating_add(bytes_out);
        if let Some(url) = relay_url.filter(|u| !u.trim().is_empty())
            && entry.active_path != Some(MachinePath::Direct)
        {
            entry.active_path = Some(MachinePath::Relay);
            entry.last_known_path = Some(MachinePath::Relay);
            entry.active_relay_url = Some(url);
            self.publish_direct_hint(pen_node_id, false);
        }
    }

    /// Record whether a Pen node's active local transport link uses a relay or a direct path.
    /// Reconnecting the same peer updates its current path in place without inflating active
    /// connection counts.
    pub fn record_connection_path(
        &self,
        pen_node_id: &str,
        relayed: bool,
        relay_url: Option<String>,
    ) {
        let mut map = self
            .relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let entry = map.entry(pen_node_id.to_owned()).or_default();
        if relayed {
            entry.active_path = Some(MachinePath::Relay);
            entry.last_known_path = Some(MachinePath::Relay);
            entry.active_relay_url = relay_url.filter(|u| !u.trim().is_empty());
        } else {
            entry.active_path = Some(MachinePath::Direct);
            entry.last_known_path = Some(MachinePath::Direct);
            entry.active_relay_url = None;
        }
        entry.active_direct_route = None;
        self.publish_direct_hint(pen_node_id, !relayed);
    }

    /// Record the path a Pen node's card link session won, as its pipe's path line named it (CONTRACT "Exact dial
    /// and the ready line"): a relay with its URL, or direct with its address class (`lan` / `tailscale`; `other`
    /// leaves the route unset).
    pub fn record_link_path(&self, pen_node_id: &str, path: &PenPath) {
        let mut map = self
            .relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let entry = map.entry(pen_node_id.to_owned()).or_default();
        match path {
            PenPath::Relay(url) => {
                entry.active_path = Some(MachinePath::Relay);
                entry.last_known_path = Some(MachinePath::Relay);
                entry.active_relay_url = url.clone().filter(|u| !u.trim().is_empty());
                entry.active_direct_route = None;
            }
            PenPath::Direct(class) => {
                entry.active_path = Some(MachinePath::Direct);
                entry.last_known_path = Some(MachinePath::Direct);
                entry.active_relay_url = None;
                entry.active_direct_route = match class {
                    DirectClass::Lan => Some(DirectRoute::Lan),
                    DirectClass::Tailscale => Some(DirectRoute::Tailscale),
                    DirectClass::Other => None,
                };
            }
        }
        self.publish_direct_hint(pen_node_id, matches!(path, PenPath::Direct(_)));
    }

    /// Record a probe-observed path hint for `DialRank` prioritization without mutating active
    /// link telemetry counters.
    pub(super) fn record_observed_path_hint(&self, pen_node_id: &str, path: &PenPath) {
        let mut map = self
            .relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let entry = map.entry(pen_node_id.to_owned()).or_default();
        entry.last_known_path = Some(match path {
            PenPath::Relay(_) => MachinePath::Relay,
            PenPath::Direct(_) => MachinePath::Direct,
        });
    }

    /// Dial priority for a Pen node: known-relayed peers yield to direct/unknown peers behind the
    /// shared [`DialGate`] so LAN/Tailscale peers are not starved behind slower relayed setups.
    pub fn dial_rank_for_node(&self, pen_node_id: &str) -> DialRank {
        let map = self
            .relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let Some(entry) = map.get(pen_node_id) else {
            return DialRank::Direct;
        };
        match entry
            .active_path
            .as_ref()
            .or(entry.last_known_path.as_ref())
        {
            Some(MachinePath::Relay) => DialRank::Relayed,
            Some(MachinePath::Direct) => DialRank::Direct,
            Some(MachinePath::Unknown(_)) | None => {
                if entry.reported_relay_url.is_some() {
                    DialRank::Relayed
                } else {
                    DialRank::Direct
                }
            }
        }
    }

    /// Clear a Pen node's active transport path and active relay URL on disconnect while keeping
    /// its monotonic `bytes_in` / `bytes_out` counters intact.
    pub fn record_connection_disconnected(&self, pen_node_id: &str) {
        let mut map = self
            .relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(entry) = map.get_mut(pen_node_id) {
            entry.active_path = None;
            entry.active_relay_url = None;
            entry.active_direct_route = None;
        }
        self.publish_direct_hint(pen_node_id, false);
    }

    /// Store an unverified relay URL self-reported by a remote peer without mutating the local
    /// transport link's `active_path` or `active_relay_url`.
    pub fn record_reported_relay_url(&self, pen_node_id: &str, relay_url: Option<String>) {
        let mut map = self
            .relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let entry = map.entry(pen_node_id.to_owned()).or_default();
        entry.reported_relay_url = relay_url.filter(|u| !u.trim().is_empty());
    }

    /// Return the currently active local transport path for `pen_node_id`, if connected.
    pub fn active_path_for_node(&self, pen_node_id: &str) -> Option<MachinePath> {
        self.relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(pen_node_id)
            .and_then(|entry| entry.active_path.clone())
    }

    /// The active path and, for a direct one, its route; both `None` while the path is unknown.
    pub fn active_route_for_node(
        &self,
        pen_node_id: &str,
    ) -> (Option<MachinePath>, Option<DirectRoute>) {
        self.relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(pen_node_id)
            .map(|entry| {
                let route = (entry.active_path == Some(MachinePath::Direct))
                    .then(|| entry.active_direct_route.clone())
                    .flatten();
                (entry.active_path.clone(), route)
            })
            .unwrap_or((None, None))
    }

    /// Return the last unverified relay URL self-reported by `pen_node_id`, if any.
    pub fn reported_relay_url_for_node(&self, pen_node_id: &str) -> Option<String> {
        self.relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(pen_node_id)
            .and_then(|entry| entry.reported_relay_url.clone())
    }

    /// Return relay/direct traffic counters tracked for a specific Pen node id.
    pub fn relay_counters_for_node(&self, pen_node_id: &str) -> RelayTrafficCounters {
        self.relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(pen_node_id)
            .map(PeerRelayState::to_counters)
            .unwrap_or_default()
    }

    /// Return relay/direct traffic counters tracked for a bound device id.
    pub fn relay_counters_for_device(&self, device_id: &str) -> RelayTrafficCounters {
        let map = self
            .relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(node_id) = self.bindings.node_of(device_id)
            && let Some(entry) = map.get(&node_id)
        {
            return entry.to_counters();
        }
        map.get(device_id)
            .map(PeerRelayState::to_counters)
            .unwrap_or_default()
    }

    /// Return aggregate relay/direct traffic counters summed across all tracked peers.
    pub fn aggregate_relay_counters(&self) -> RelayTrafficCounters {
        let map = self
            .relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let mut total = RelayTrafficCounters::default();
        for entry in map.values() {
            total.merge(&entry.to_counters());
        }
        total
    }

    /// Return the known [DrainState] for `device_id` (explicit state, else last reported status,
    /// else [DrainState::Active]).
    pub fn machine_drain_state(&self, device_id: &str) -> DrainState {
        if let Some(state) = self
            .drain_states
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(device_id)
            .copied()
        {
            return state;
        }
        self.cached_host_status(device_id)
            .and_then(|s| s.drain_state)
            .unwrap_or(DrainState::Active)
    }

    /// Record the [DrainState] a machine just reported for itself (#4438: it answered a fleet-wide drain change).
    /// Updates the tracked state and the machine's cached host status together, so neither shows the state it
    /// left until its next status arrives.
    pub fn record_target_drain_state(&self, device_id: &str, state: DrainState) {
        if let Some(node) = self.bindings.node_of(device_id)
            && let Some(status) = self
                .members
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get_mut(&node)
                .and_then(|m| m.last_status.as_mut())
        {
            status.drain_state = Some(state);
        }
        self.set_machine_drain_state(device_id, state);
    }

    /// Set the tracked [DrainState] for `device_id` and wake fleet subscribers.
    pub fn set_machine_drain_state(&self, device_id: &str, state: DrainState) {
        {
            let mut map = self.drain_states.lock().unwrap_or_else(|p| p.into_inner());
            if state == DrainState::Active {
                map.remove(device_id);
            } else {
                map.insert(device_id.to_owned(), state);
            }
        }
        self.notify_change();
    }

    /// Project all bound current mesh members with their [DrainState] and [RelayTrafficCounters].
    pub fn fleet_machine_telemetry(&self) -> Vec<FleetMachineTelemetry> {
        self.fleet_machines()
            .into_iter()
            .map(|machine| {
                let device_id = machine.status.machine.node_id.clone();
                let drain_state = self.machine_drain_state(&device_id);
                let relay = self.relay_counters_for_device(&device_id);
                goat2_fleet::project_fleet_machine_telemetry(&machine, drain_state, Some(relay))
            })
            .collect()
    }
}
