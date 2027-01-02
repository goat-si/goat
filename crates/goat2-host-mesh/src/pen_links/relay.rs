//! Relay traffic, connection paths, relay health scoring, direct-path diagnostics, drain state
//! and machine telemetry.

use super::*;

/// How long a peer that answered `no_direct_path` skips redundant `service.dial.direct` probes
/// unless `notify_direct_mode_changed` or a direct path observation clears it.
const NO_DIRECT_PATH_CACHE_TTL: Duration = Duration::from_secs(300);

/// Per-peer relay/direct transport telemetry state.
///
/// Keeps monotonic byte totals separate from the currently active local link transport path
/// (`Option<MachinePath>`) so reconnecting a peer never inflates active connection counts,
/// disconnecting clears `active_path` and `active_relay_url`, and unverified remote self-reports
/// (`reported_relay_url`) never mark a locally direct link as relayed.
#[derive(Debug, Clone, Default)]
pub(super) struct PeerRelayState {
    pub(super) bytes_in: u64,
    pub(super) bytes_out: u64,
    pub(super) active_path: Option<MachinePath>,
    /// Most recently observed local path (direct vs relay), preserved across disconnects as a
    /// `DialRank` hint for subsequent reconnects/probes without affecting active link telemetry.
    pub(super) last_known_path: Option<MachinePath>,
    pub(super) active_relay_url: Option<String>,
    /// The address class of a direct active path, when Pen named one.
    pub(super) active_direct_route: Option<DirectRoute>,
    pub(super) reported_relay_url: Option<String>,
}

impl PeerRelayState {
    pub(super) fn to_counters(&self) -> RelayTrafficCounters {
        let (direct_connections, relayed_connections, active_relay_url) = match &self.active_path {
            Some(MachinePath::Direct) => (1, 0, None),
            Some(MachinePath::Relay) => (0, 1, self.active_relay_url.clone()),
            Some(MachinePath::Unknown(_)) | None => (0, 0, None),
        };
        RelayTrafficCounters {
            bytes_in: self.bytes_in,
            bytes_out: self.bytes_out,
            relayed_connections,
            direct_connections,
            active_relay_url,
        }
    }
}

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
            entry.active_direct_route = None;
        } else {
            entry.active_path = Some(MachinePath::Direct);
            entry.last_known_path = Some(MachinePath::Direct);
            entry.active_relay_url = None;
        }
        drop(map);
        if !relayed {
            self.clear_no_direct_path_cache(pen_node_id);
        }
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
        let is_direct = matches!(path, PenPath::Direct(_));
        drop(map);
        if is_direct {
            self.clear_no_direct_path_cache(pen_node_id);
        }
        self.publish_direct_hint(pen_node_id, is_direct);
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
        drop(map);
        if matches!(path, PenPath::Direct(_)) {
            self.clear_no_direct_path_cache(pen_node_id);
        }
    }

    /// Dial priority for a Pen node: known-relayed peers yield to direct/unknown peers behind the
    /// shared [`DialGate`] so LAN/Tailscale peers are not starved behind slower relayed setups.
    /// Peers with known Tailscale reachability (`100.64.0.0/10`) are never demoted solely by an
    /// unverified remote `reported_relay_url` before a local path is observed.
    pub fn dial_rank_for_node(&self, pen_node_id: &str) -> DialRank {
        let (path_hint, has_reported_relay) = {
            let map = self
                .relay_counters
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let Some(entry) = map.get(pen_node_id) else {
                return DialRank::Direct;
            };
            let path = entry
                .active_path
                .as_ref()
                .or(entry.last_known_path.as_ref())
                .cloned();
            (path, entry.reported_relay_url.is_some())
        };
        match path_hint {
            Some(MachinePath::Relay) => DialRank::Relayed,
            Some(MachinePath::Direct) => DialRank::Direct,
            Some(MachinePath::Unknown(_)) | None => {
                if !has_reported_relay {
                    return DialRank::Direct;
                }
                let has_tailscale_ip = self
                    .members
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .get(pen_node_id)
                    .and_then(|m| m.last_status.as_ref())
                    .and_then(|s| s.tailscale_ipv4.as_deref())
                    .and_then(|ip| ip.parse::<std::net::Ipv4Addr>().ok())
                    .is_some_and(|v4| goat2_mesh::pen::is_tailscale_ipv4(&v4));
                if has_tailscale_ip {
                    DialRank::Direct
                } else {
                    DialRank::Relayed
                }
            }
        }
    }

    pub(super) fn relay_now_ms(&self) -> u64 {
        u64::try_from(self.relay_health_epoch.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn pen_channel(&self) -> Option<PenChannel> {
        self.pen_node.as_ref().map(|(ch, _)| *ch)
    }

    fn pen_home(&self) -> Option<&Path> {
        self.pen_node.as_ref().map(|(_, dir)| dir.as_path())
    }

    pub(super) fn publish_relay_health(&self) {
        let Some(ch) = self.pen_channel() else {
            return;
        };
        let snapshot = self
            .relay_health
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        crate::pen_snapshot::record_relay_health(
            ch,
            &self.self_id,
            snapshot,
            self.relay_health_epoch,
        );
    }

    /// Update the multi-relay health scorer with the latest Pen snapshot relays. Returns relays
    /// that transitioned out of `up` and wakes relayed links when any relay recovers to `up`.
    pub fn sync_relays(&self, relays: &[SnapshotRelay]) -> Vec<String> {
        *self
            .last_snapshot_relays
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = relays.to_vec();
        let now_ms = self.relay_now_ms();
        let (lost, had_recovery) = {
            let mut health = self.relay_health.lock().unwrap_or_else(|p| p.into_inner());
            let prev_up: HashSet<String> = health
                .telemetry(now_ms)
                .endpoints
                .into_iter()
                .filter(|e| e.uplink.is_up())
                .map(|e| e.key)
                .collect();
            let lost = health.sync_uplinks(relays, now_ms);
            let recovered = relays.iter().any(|r| {
                r.uplink == "up"
                    && !prev_up.contains(&goat2_mesh::relay_health::canonical_relay_key(&r.url))
            });
            (lost, recovered)
        };
        self.publish_relay_health();
        if had_recovery {
            self.direct_upgrade_wake.notify_waiters();
        }
        lost
    }

    fn refresh_observed_snapshot_relays(&self) -> Vec<SnapshotRelay> {
        if let Some(observed) =
            crate::pen_snapshot::snapshot_relays_for(self.pen_channel(), &self.self_id)
        {
            let changed = {
                let held = self
                    .last_snapshot_relays
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                *held != observed
            };
            if changed {
                let _ = self.sync_relays(&observed);
            }
            return observed;
        }
        self.last_snapshot_relays
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Rank snapshot relays using live EWMA latency, circuit-breaker state, uplink status, and
    /// primary/standby roles.
    pub fn ranked_relays(
        &self,
        relays: &[SnapshotRelay],
        roles: &goat2_pen_proto::relay_roles::RelayRoles,
    ) -> Vec<String> {
        let now_ms = self.relay_now_ms();
        let health = self.relay_health.lock().unwrap_or_else(|p| p.into_inner());
        crate::pen_snapshot::rank_snapshot_relays(relays, roles, &health, now_ms)
    }

    /// Record a successful dial/session over `relay_url` with its observed setup latency.
    pub fn record_relay_dial_success(&self, relay_url: &str, rtt: Duration) {
        let now_ms = self.relay_now_ms();
        self.relay_health
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .record_success(relay_url, rtt.as_secs_f64() * 1000.0, now_ms);
        self.publish_relay_health();
    }

    /// Record a failed dial/probe against `relay_url`, advancing its circuit-breaker state.
    pub fn record_relay_dial_failure(&self, relay_url: &str) {
        let now_ms = self.relay_now_ms();
        self.relay_health
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .record_failure(relay_url, now_ms);
        self.publish_relay_health();
    }

    pub(super) fn record_relay_failover(
        &self,
        from_relay: &str,
        to_relay: Option<&str>,
        reason: FailoverReason,
    ) {
        let now_ms = self.relay_now_ms();
        self.relay_health
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .record_failover(from_relay, to_relay, reason, now_ms);
        self.publish_relay_health();
    }

    fn snapshot_relay_candidates(
        &self,
        snapshot_relays: &[SnapshotRelay],
    ) -> (Vec<goat2_mesh::relay_health::RelayCandidate>, Vec<String>) {
        let (roles, has_authoritative_home) = crate::pen_snapshot::effective_roles_for(
            self.pen_channel(),
            &self.self_id,
            self.pen_home(),
        );
        let prior_standby = if has_authoritative_home {
            HashSet::new()
        } else {
            crate::pen_snapshot::observed_standby_for(self.pen_channel(), &self.self_id)
        };
        let mut promoted_primaries = Vec::new();
        let candidates = snapshot_relays
            .iter()
            .map(|r| {
                let key = goat2_mesh::relay_health::canonical_relay_key(&r.url);
                let is_parked = r.uplink.trim().eq_ignore_ascii_case("standby");
                let role = if roles.is_standby(&r.url)
                    || is_parked
                    || (!has_authoritative_home && prior_standby.contains(&key))
                {
                    goat2_mesh::relay_health::RelayRole::Standby
                } else {
                    if has_authoritative_home {
                        promoted_primaries.push(key);
                    }
                    goat2_mesh::relay_health::RelayRole::Primary
                };
                goat2_mesh::relay_health::RelayCandidate::from_snapshot(r, role)
            })
            .collect();
        if !promoted_primaries.is_empty() {
            crate::pen_snapshot::clear_observed_standby_for(
                self.pen_channel(),
                &self.self_id,
                &promoted_primaries,
            );
        }
        (candidates, promoted_primaries)
    }

    fn apply_promoted_primaries(health: &mut RelaySelector, promoted_primaries: &[String]) {
        for key in promoted_primaries {
            health.clear_observed_standby(key);
        }
    }

    /// Snapshot multi-relay EWMA latency, circuit-breaker, and failover telemetry.
    pub fn relay_health_telemetry(&self) -> RelayFailoverTelemetry {
        let now_ms = self.relay_now_ms();
        self.relay_health
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .telemetry(now_ms)
    }

    /// Whether a link pinned on `current_relay` should probe `service.dial.primary` right now.
    ///
    /// Separated from switching (`should_commit_relay_switch`): allows probing the effective
    /// primary whenever it differs from `current_relay`, is `Up`, and is not `Open`. Disk role
    /// overlays are read before taking `relay_health` so no synchronous I/O runs under the lock.
    pub(super) fn should_attempt_primary_relay(&self, current_relay: &str) -> bool {
        let snapshot_relays = self.refresh_observed_snapshot_relays();
        let now_ms = self.relay_now_ms();
        if !snapshot_relays.is_empty() {
            let (candidates, promoted) = self.snapshot_relay_candidates(&snapshot_relays);
            let mut health = self.relay_health.lock().unwrap_or_else(|p| p.into_inner());
            Self::apply_promoted_primaries(&mut health, &promoted);
            return health.should_probe_primary(current_relay, &candidates, now_ms);
        }
        let health = self.relay_health.lock().unwrap_or_else(|p| p.into_inner());
        let cur_key = goat2_mesh::relay_health::canonical_relay_key(current_relay);
        let snap = health.telemetry(now_ms);
        let others: Vec<_> = snap.endpoints.iter().filter(|e| e.key != cur_key).collect();
        if others.is_empty() {
            return true;
        }
        others.iter().any(|e| {
            !matches!(
                e.circuit,
                goat2_mesh::relay_health::CircuitState::Open { .. }
            )
        })
    }

    /// Whether a verified primary-relay candidate on `to_relay` should replace the active link on
    /// `from_relay`. Returns the failover reason to commit and record, or `None` when the probe
    /// only served to verify/close a half-open primary while `from_relay` remains healthier.
    pub(super) fn should_commit_relay_switch(
        &self,
        from_relay: &str,
        to_relay: &str,
    ) -> Option<FailoverReason> {
        let snapshot_relays = self.refresh_observed_snapshot_relays();
        if snapshot_relays.is_empty() {
            return Some(FailoverReason::PrimaryRecovered);
        }
        let now_ms = self.relay_now_ms();
        let (candidates, promoted) = self.snapshot_relay_candidates(&snapshot_relays);
        let mut health = self.relay_health.lock().unwrap_or_else(|p| p.into_inner());
        Self::apply_promoted_primaries(&mut health, &promoted);
        let to_key = goat2_mesh::relay_health::canonical_relay_key(to_relay);
        if let Some((target, reason)) = health.should_failover(from_relay, &candidates, now_ms)
            && goat2_mesh::relay_health::canonical_relay_key(&target) == to_key
        {
            return Some(reason);
        }
        let ranked = health.rank_candidates(&candidates, now_ms);
        let primary_key = health
            .configured_primary(&candidates)
            .map(|c| goat2_mesh::relay_health::canonical_relay_key(&c.url));
        if primary_key.as_deref() == Some(to_key.as_str())
            && ranked.first().is_some_and(|best| {
                goat2_mesh::relay_health::canonical_relay_key(&best.url) == to_key
            })
        {
            return Some(FailoverReason::PrimaryRecovered);
        }
        None
    }

    pub(super) fn best_remaining_relay(&self, excluding: &HashSet<String>) -> Option<String> {
        let snapshot_relays = self.refresh_observed_snapshot_relays();
        if snapshot_relays.is_empty() {
            return None;
        }
        let now_ms = self.relay_now_ms();
        let (candidates, promoted) = self.snapshot_relay_candidates(&snapshot_relays);
        let mut health = self.relay_health.lock().unwrap_or_else(|p| p.into_inner());
        Self::apply_promoted_primaries(&mut health, &promoted);
        health
            .rank_candidates(&candidates, now_ms)
            .into_iter()
            .find(|r| r.uplink.is_up() && !excluding.contains(&relay_uplink::relay_key(&r.url)))
            .map(|r| r.url)
    }

    /// Record a successful direct P2P upgrade/connection for `pen_node_id`.
    pub fn record_direct_success(&self, pen_node_id: &str) {
        self.clear_no_direct_path_cache(pen_node_id);
        self.direct_diagnostics
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(pen_node_id.to_owned())
            .or_default()
            .record_success();
    }

    /// Record a structured direct-path failure reason for `pen_node_id`.
    /// On `NoDirectAddress`, arms the negative-cache TTL ONLY when no unexpired cache entry
    /// exists so cache hits cannot slide expiry indefinitely.
    pub fn record_direct_failure(&self, pen_node_id: &str, reason: DirectFailureReason) {
        if reason == DirectFailureReason::NoDirectAddress {
            let now = tokio::time::Instant::now();
            let mut cache = self
                .no_direct_path_until
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let still_cached = cache.get(pen_node_id).is_some_and(|until| now < *until);
            if !still_cached {
                cache.insert(pen_node_id.to_owned(), now + NO_DIRECT_PATH_CACHE_TTL);
            }
        }
        self.direct_diagnostics
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(pen_node_id.to_owned())
            .or_default()
            .record_failure(reason);
    }

    pub(super) fn clear_no_direct_path_cache(&self, pen_node_id: &str) {
        self.no_direct_path_until
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(pen_node_id);
    }

    pub(super) fn clear_all_no_direct_path_cache(&self) {
        self.no_direct_path_until
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
    }

    /// True while `pen_node_id` is in its bounded `no_direct_path` negative-cache window.
    pub(super) fn direct_upgrade_cached_absent(&self, pen_node_id: &str) -> bool {
        let now = tokio::time::Instant::now();
        let mut cache = self
            .no_direct_path_until
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        match cache.get(pen_node_id).copied() {
            Some(until) if now < until => true,
            Some(_) => {
                cache.remove(pen_node_id);
                false
            }
            None => false,
        }
    }

    /// Clear `no_direct_path` negative caches and wake relayed links to re-probe direct paths
    /// immediately (e.g. after `DirectMode` transitions from `Off` to `Tailnet`/`Lan`).
    pub fn notify_direct_mode_changed(&self) {
        self.no_direct_path_until
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
        self.direct_upgrade_wake.notify_waiters();
    }

    /// Structured direct-path diagnostics for a specific Pen node id.
    pub fn direct_diagnostics_for_node(&self, pen_node_id: &str) -> DirectFailureDiagnostics {
        self.direct_diagnostics
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(pen_node_id)
            .cloned()
            .unwrap_or_default()
    }

    /// Aggregate structured direct-path diagnostics summed across all tracked peers.
    pub fn aggregate_direct_diagnostics(&self) -> DirectFailureDiagnostics {
        let map = self
            .direct_diagnostics
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let mut total = DirectFailureDiagnostics::default();
        for entry in map.values() {
            total.merge(entry);
        }
        total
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

#[cfg(test)]
mod ha_and_direct_tests {
    use super::*;
    use goat2_contracts::MeshHello;
    use goat2_mesh::relay_health::CircuitState;
    use goat2_pen_proto::relay_roles::{RelayRole, RelayRoles};

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    const T: &str = "2026-12-11T00:00:00Z";

    struct NeverConnect;
    impl PeerTransport for NeverConnect {
        fn open(&self, _target: ServiceTarget) -> TransportFuture {
            Box::pin(std::future::pending())
        }
    }

    #[tokio::test]
    async fn multi_relay_ha_telemetry_demotes_lost_relay_and_tracks_direct_diagnostics() {
        let bindings = Arc::new(Bindings::in_memory());
        bindings.check_and_bind("device-a", A, T).unwrap();
        let pen = PenLinks::with_transport(
            Arc::new(NeverConnect),
            "self".into(),
            RemoteLinks::new(),
            bindings,
            Arc::new(IdentityAlerts::default()),
            None,
        );
        pen.sync(&[SnapshotMember {
            node_id: A.into(),
            noise_pub: "x".into(),
            name: "Peer".into(),
            online: true,
        }]);
        pen.set_machine_interest(1, None, "device-a", MachineInterest::Focus)
            .unwrap();
        let link_gen = pen.members.lock().unwrap().get(A).unwrap().link_gen;
        let conn_gen = pen
            .on_link_connected(
                A,
                "device-a",
                link_gen,
                PeerHello {
                    hello: MeshHello {
                        protocol_version: 1,
                        min_protocol_version: 1,
                        capabilities: vec!["cards".into()],
                        host_version: "1".into(),
                    },
                    machine: MachineRef {
                        node_id: "device-a".into(),
                        name: "Peer".into(),
                    },
                },
            )
            .unwrap();
        pen.on_link_path(
            A,
            link_gen,
            conn_gen,
            &PenPath::Relay(Some("https://r1.example".into())),
        );
        pen.record_relay_dial_success("https://r1.example", Duration::from_millis(30));
        pen.record_relay_dial_success("https://r2.example", Duration::from_millis(60));
        let mut roles = RelayRoles::new();
        roles.set("https://sb.example", RelayRole::Standby);

        assert_eq!(
            pen.retire_links_on_lost_relays(&["https://r1.example".into()]),
            vec![A.to_owned()]
        );
        let ranked = pen.ranked_relays(
            &[
                SnapshotRelay {
                    url: "https://r1.example".into(),
                    uplink: "connecting".into(),
                },
                SnapshotRelay {
                    url: "https://r2.example".into(),
                    uplink: "up".into(),
                },
                SnapshotRelay {
                    url: "https://sb.example".into(),
                    uplink: "up".into(),
                },
            ],
            &roles,
        );
        assert_eq!(ranked[0], "https://r2.example");
        assert_eq!(ranked[2], "https://r1.example");
        let tel = pen.relay_health_telemetry();
        assert_eq!(tel.failovers, 1);
        assert_eq!(tel.last_failover_reason, Some(FailoverReason::UplinkLost));

        pen.record_relay_dial_success("https://r2.example", Duration::from_millis(20));
        pen.sync_relays(&[
            SnapshotRelay {
                url: "https://r1.example".into(),
                uplink: "up".into(),
            },
            SnapshotRelay {
                url: "https://r2.example".into(),
                uplink: "up".into(),
            },
        ]);
        // r1 just entered HalfOpen while Primary r2 is healthy: r1 must still be probe-eligible.
        assert!(pen.should_attempt_primary_relay("https://r2.example"));
        // If r1 verifies with worse RTT than r2, circuit closes without flapping off r2, AND r1
        // stays eligible for periodic re-verification so improved RTT can later be observed.
        pen.record_relay_dial_success("https://r1.example", Duration::from_millis(200));
        assert_eq!(
            pen.should_commit_relay_switch("https://r2.example", "https://r1.example"),
            None
        );
        assert!(pen.should_attempt_primary_relay("https://r2.example"));
        // Once r1's RTT beats r2, switching back to primary r1 commits with PrimaryRecovered.
        for _ in 0..8 {
            pen.record_relay_dial_success("https://r1.example", Duration::from_millis(10));
        }
        assert_eq!(
            pen.should_commit_relay_switch("https://r2.example", "https://r1.example"),
            Some(FailoverReason::PrimaryRecovered)
        );
        let recovered = pen.relay_health_telemetry();
        assert!(
            recovered
                .endpoints
                .iter()
                .any(|e| e.url == "https://r1.example" && e.circuit == CircuitState::Closed)
        );
        assert!(recovered.recoveries >= 1);

        let sr = |pairs: &[(&str, &str)]| -> Vec<SnapshotRelay> {
            pairs
                .iter()
                .map(|(u, up)| SnapshotRelay {
                    url: (*u).into(),
                    uplink: (*up).into(),
                })
                .collect()
        };
        let (sb, r1, r2) = (
            "https://sb.example",
            "https://r1.example",
            "https://r2.example",
        );
        // Standby-first `[S standby, A primary, B current]`: Closed, Open (probe+commit), HalfOpen,
        // and the 60s make-before-break overlap (`S parked -> S up/current -> A up while S up`).
        pen.sync_relays(&sr(&[(sb, "standby"), (r1, "up"), (r2, "up")]));
        assert!(pen.should_attempt_primary_relay(r2));
        assert_eq!(
            pen.should_commit_relay_switch(r2, r1),
            Some(FailoverReason::PrimaryRecovered)
        );
        for _ in 0..3 {
            pen.record_relay_dial_failure(r1);
        }
        assert!(!pen.should_attempt_primary_relay(r2));
        assert_eq!(pen.should_commit_relay_switch(r2, r1), None);
        pen.sync_relays(&sr(&[(sb, "up"), (r1, "connecting"), (r2, "connecting")]));
        pen.sync_relays(&sr(&[(sb, "up"), (r1, "up"), (r2, "up")]));
        assert!(pen.should_attempt_primary_relay(sb));
        assert!(pen.should_attempt_primary_relay(r2));
        pen.record_relay_dial_success(r1, Duration::from_millis(10));
        assert_eq!(
            pen.should_commit_relay_switch(sb, r1),
            Some(FailoverReason::PrimaryRecovered)
        );

        // Disk-backed `relay-roles.json` on a real PenLinks home: overlap + removal promotion.
        let tmp = tempfile::tempdir().unwrap();
        let roles_path = tmp.path().join("relay-roles.json");
        std::fs::write(
            &roles_path,
            r#"{"primary":[],"standby":["https://sb.example"]}"#,
        )
        .unwrap();
        let disk_pen = PenLinks::new(
            PenNode {
                dir: tmp.path().to_path_buf(),
                channel: PenChannel::Dev,
            },
            PathBuf::from("/nonexistent-pen"),
            "disk-self".into(),
            RemoteLinks::new(),
            Arc::new(Bindings::in_memory()),
            Arc::new(IdentityAlerts::default()),
        );
        disk_pen.sync_relays(&sr(&[(sb, "standby"), (r1, "up")]));
        disk_pen.sync_relays(&sr(&[(sb, "up"), (r1, "up")]));
        assert!(disk_pen.should_attempt_primary_relay(sb));
        assert_eq!(
            disk_pen.should_commit_relay_switch(sb, r1),
            Some(FailoverReason::PrimaryRecovered)
        );
        std::fs::remove_file(&roles_path).unwrap();
        assert!(disk_pen.should_attempt_primary_relay(r1));
        disk_pen.record_relay_dial_success(sb, Duration::from_millis(5));
        disk_pen.record_relay_dial_success(r1, Duration::from_millis(20));
        assert_eq!(
            disk_pen.should_commit_relay_switch(r1, sb),
            Some(FailoverReason::PrimaryRecovered)
        );
        disk_pen.stop();

        pen.record_direct_failure(A, DirectFailureReason::NoDirectAddress);
        assert!(pen.direct_upgrade_cached_absent(A));
        let first_expiry = pen.no_direct_path_until.lock().unwrap().get(A).copied();
        pen.record_direct_failure(A, DirectFailureReason::NoDirectAddress);
        assert_eq!(
            pen.no_direct_path_until.lock().unwrap().get(A).copied(),
            first_expiry,
            "cache hits must not slide negative-cache expiry"
        );
        assert_eq!(pen.direct_diagnostics_for_node(A).no_direct_address, 2);
        pen.notify_direct_mode_changed();
        assert!(!pen.direct_upgrade_cached_absent(A));
        pen.record_direct_success(A);
        assert_eq!(pen.aggregate_direct_diagnostics().successes, 1);

        // Fallback-only session (no snapshot yet) must still allow probing unknown primary.
        let fallback_only = PenLinks::with_transport(
            Arc::new(NeverConnect),
            "fallback-self".into(),
            RemoteLinks::new(),
            Arc::new(Bindings::in_memory()),
            Arc::new(IdentityAlerts::default()),
            None,
        );
        fallback_only
            .record_relay_dial_success("https://fallback.example", Duration::from_millis(50));
        assert!(fallback_only.should_attempt_primary_relay("https://fallback.example"));
        fallback_only.stop();
        pen.stop();
    }
}
