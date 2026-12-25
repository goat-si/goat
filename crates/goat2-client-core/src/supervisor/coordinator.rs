//! Top-level deterministic coordinator uniting [`HostCatalog`], [`ConnectionGovernor`],
//! [`RouteRaceEngine`], and [`EventDrainQueue`].

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::contracts::{AppLifecyclePhase, ClientSurface};

use super::catalog::{CatalogHostInput, HostCatalog};
use super::drain::EventDrainQueue;
use super::events::{
    GovernorHostState, NetworkConnectivity, RouteCandidate, SocketEvictionReason,
    SupervisorCommand, SupervisorEvent, SupervisorEventBatch, SupervisorStats,
};
use super::governor::{ConnectionGovernor, GovernorEffects};
use super::governor_lifecycle::is_stale_background_command;
use super::hub_failover::HubFailoverMachine;
use super::link_telemetry::ObservedLink;
use super::machine_interest::MachineInterestFolder;
use super::route_race::RouteRaceEngine;
use super::types::{
    CatalogDiff, CatalogHostEntry, CatalogMachineSummary, ConnectionStatus, DirectAddressHint,
    DrainState, MachineConnectionKind, PeerReachability, RouteKind, RoutePreference,
    SupervisorConfig, SupervisorError,
};

const MAX_ROUTE_ID_BYTES: usize = 128;
const MAX_ROUTE_ENDPOINT_BYTES: usize = 320;

/// Pure deterministic coordinator for catalog reconciliation, connection governance,
/// parallel route racing, 1:1 `socket_id` fencing, and wake-signal pull-drain batching.
#[derive(Debug)]
pub struct ConnectionSupervisor {
    pub(crate) catalog: HostCatalog,
    pub(crate) governor: ConnectionGovernor,
    pub(crate) router: RouteRaceEngine,
    pub(crate) events: EventDrainQueue,
    pub(crate) commands: VecDeque<SupervisorCommand>,
    pub(crate) hub_failover: HubFailoverMachine,
    pub(crate) hub_failover_enabled: bool,
    pub(crate) syncing_hub_failover: bool,
    pub(crate) hub_candidate_overrides: BTreeMap<String, (bool, bool)>,
    pub(crate) interest_folder: MachineInterestFolder,
    pub(crate) stale_socket_events_dropped: u64,
    pub(crate) failovers_triggered: u64,
    pub(crate) last_now_ms: u64,
    /// What apps that dial on their own reported, by host.
    pub(crate) observed_links: BTreeMap<String, ObservedLink>,
    /// The last `tick`, while nothing changed that lets it do more: its deadlines are not reported again.
    pub(crate) ticked_at_ms: Option<u64>,
}

impl Default for ConnectionSupervisor {
    fn default() -> Self {
        Self::with_default_config()
    }
}

impl ConnectionSupervisor {
    /// Construct a supervisor with validated configuration.
    pub fn new(config: SupervisorConfig) -> Result<Self, SupervisorError> {
        config.validate()?;
        Ok(Self::build(config))
    }

    /// Construct a supervisor with [`SupervisorConfig::default`].
    pub fn with_default_config() -> Self {
        Self::build(SupervisorConfig::default())
    }

    fn build(config: SupervisorConfig) -> Self {
        let router = RouteRaceEngine::new(
            config.sticky_hysteresis_ms,
            config.hysteresis_rtt_margin_ms,
            config.better_route_cooldown_ms,
        );
        let events = EventDrainQueue::new(config.max_queued_events);
        let governor = ConnectionGovernor::new(config);
        Self {
            catalog: HostCatalog::new(),
            governor,
            router,
            events,
            commands: VecDeque::new(),
            hub_failover: HubFailoverMachine::default(),
            hub_failover_enabled: false,
            syncing_hub_failover: false,
            hub_candidate_overrides: BTreeMap::new(),
            interest_folder: MachineInterestFolder::default(),
            stale_socket_events_dropped: 0,
            failovers_triggered: 0,
            last_now_ms: 0,
            observed_links: BTreeMap::new(),
            ticked_at_ms: None,
        }
    }

    pub fn apply_catalog_snapshot(
        &mut self,
        inputs: Vec<CatalogHostInput>,
    ) -> Result<CatalogDiff, SupervisorError> {
        self.ticked_at_ms = None;
        let diff = self.catalog.apply_snapshot(inputs)?;
        for id in &diff.removed {
            self.teardown_removed_host(id);
            self.events.push(SupervisorEvent::CatalogHostRemoved {
                environment_id: id.clone(),
            });
        }
        for host in diff.added.iter().chain(diff.updated.iter()) {
            self.reconcile_catalog_host(host);
            self.events
                .push(SupervisorEvent::CatalogHostUpserted { host: host.clone() });
        }
        if !diff.is_empty() {
            self.sync_hub_failover_catalog(self.last_now_ms);
        }
        Ok(diff)
    }

    pub fn upsert_host(
        &mut self,
        input: CatalogHostInput,
    ) -> Result<Option<CatalogHostEntry>, SupervisorError> {
        self.ticked_at_ms = None;
        let changed = self.catalog.upsert_host(input)?;
        if let Some(host) = &changed {
            self.reconcile_catalog_host(host);
            self.events
                .push(SupervisorEvent::CatalogHostUpserted { host: host.clone() });
            self.sync_hub_failover_catalog(self.last_now_ms);
        }
        Ok(changed)
    }

    pub fn remove_host(&mut self, environment_id: &str) -> bool {
        self.ticked_at_ms = None;
        if !self.catalog.remove_host(environment_id) {
            return false;
        }
        self.teardown_removed_host(environment_id);
        self.events.push(SupervisorEvent::CatalogHostRemoved {
            environment_id: environment_id.to_owned(),
        });
        self.sync_hub_failover_catalog(self.last_now_ms);
        true
    }

    pub fn update_direct_addresses(
        &mut self,
        environment_id: &str,
        addresses: Vec<DirectAddressHint>,
        route_preference: Option<RoutePreference>,
    ) -> Result<Option<CatalogHostEntry>, SupervisorError> {
        self.ticked_at_ms = None;
        let changed =
            self.catalog
                .update_direct_addresses(environment_id, addresses, route_preference)?;
        if let Some(host) = &changed {
            self.reconcile_catalog_host(host);
            self.events
                .push(SupervisorEvent::CatalogHostUpserted { host: host.clone() });
            self.sync_hub_failover_catalog(self.last_now_ms);
        }
        Ok(changed)
    }

    pub fn update_host_health(
        &mut self,
        environment_id: &str,
        reachability: PeerReachability,
        drain_state: DrainState,
        server_version: Option<String>,
        last_seen_ms: Option<u64>,
    ) -> Result<Option<CatalogHostEntry>, SupervisorError> {
        let changed = self.catalog.update_host_health(
            environment_id,
            reachability,
            drain_state,
            server_version,
            last_seen_ms,
        )?;
        if let Some(host) = &changed {
            self.events
                .push(SupervisorEvent::CatalogHostUpserted { host: host.clone() });
        }
        Ok(changed)
    }

    pub fn export_direct_hints_json(&self) -> Result<String, SupervisorError> {
        self.catalog.export_direct_hints_json()
    }

    pub fn import_direct_hints_json(
        &mut self,
        raw_json: &str,
    ) -> Result<Vec<CatalogHostEntry>, SupervisorError> {
        self.ticked_at_ms = None;
        let updated = self.catalog.import_direct_hints_json(raw_json)?;
        for host in &updated {
            self.reconcile_catalog_host(host);
            self.events
                .push(SupervisorEvent::CatalogHostUpserted { host: host.clone() });
        }
        Ok(updated)
    }

    pub fn catalog_revision(&self) -> u64 {
        self.catalog.revision()
    }

    pub fn catalog_entries(&self) -> Vec<CatalogHostEntry> {
        self.catalog.entries()
    }

    pub fn catalog_summaries(&self) -> Vec<CatalogMachineSummary> {
        self.catalog.summaries()
    }

    pub fn host_entry(&self, environment_id: &str) -> Option<&CatalogHostEntry> {
        self.catalog.get(environment_id)
    }

    pub fn set_home_host(&mut self, environment_id: Option<String>) {
        self.ticked_at_ms = None;
        let mut effects = GovernorEffects::default();
        self.governor.set_home_host(environment_id, &mut effects);
        self.absorb_effects(effects);
    }

    pub fn focus_host(&mut self, environment_id: Option<String>, now_ms: u64) {
        self.ticked_at_ms = None;
        self.observe_time(now_ms);
        self.governor.focus_host(environment_id, now_ms);
    }

    pub fn set_lifecycle_phase(&mut self, phase: AppLifecyclePhase, now_ms: u64) {
        self.ticked_at_ms = None;
        self.observe_time(now_ms);
        let mut effects = GovernorEffects::default();
        let to_resume = self
            .governor
            .set_lifecycle_phase(phase, now_ms, &mut effects);
        if self.governor.is_background_restricted() {
            self.cancel_pending_dials_for_restriction(&mut effects);
        } else if matches!(
            phase,
            AppLifecyclePhase::Active | AppLifecyclePhase::Foregrounding
        ) {
            self.interest_folder.on_foreground_resumed();
            for link in self.observed_links.values_mut() {
                link.restart_outage(now_ms);
            }
            self.commands
                .retain(|cmd| !is_stale_background_command(cmd));
            effects
                .commands
                .retain(|cmd| !is_stale_background_command(cmd));
        }
        self.absorb_effects(effects);
        self.schedule_ranked_eligible_hosts(to_resume, now_ms);
        if self.governor.is_background_restricted() {
            self.on_hub_failover_paused(now_ms);
        } else if matches!(
            phase,
            AppLifecyclePhase::Active | AppLifecyclePhase::Foregrounding
        ) {
            self.sync_hub_failover_watched_health(now_ms);
        }
    }

    pub fn set_tab_visible(&mut self, visible: bool) {
        self.ticked_at_ms = None;
        let was_visible = self.governor.tab_visible();
        let mut effects = GovernorEffects::default();
        self.governor.set_tab_visible(visible, &mut effects);
        if !was_visible && visible {
            self.interest_folder.on_foreground_resumed();
        }
        self.absorb_effects(effects);
    }

    pub fn set_client_surface(&mut self, surface: ClientSurface, now_ms: u64) {
        self.ticked_at_ms = None;
        self.observe_time(now_ms);
        let was_bg = self.governor.is_background_restricted();
        let mut effects = GovernorEffects::default();
        let to_resume = self
            .governor
            .set_client_surface(surface, now_ms, &mut effects);
        let now_bg = self.governor.is_background_restricted();
        if now_bg {
            self.cancel_pending_dials_for_restriction(&mut effects);
        } else if was_bg {
            self.interest_folder.on_foreground_resumed();
        }
        self.absorb_effects(effects);
        self.schedule_ranked_eligible_hosts(to_resume, now_ms);
        if !was_bg && now_bg {
            self.on_hub_failover_paused(now_ms);
        } else if was_bg && !now_bg {
            self.sync_hub_failover_watched_health(now_ms);
        }
    }

    pub fn set_network_connectivity(&mut self, connectivity: NetworkConnectivity, now_ms: u64) {
        self.ticked_at_ms = None;
        self.observe_time(now_ms);
        let mut effects = GovernorEffects::default();
        let eligible = self
            .governor
            .set_connectivity(connectivity, now_ms, &mut effects);
        if connectivity == NetworkConnectivity::Offline {
            self.cancel_pending_dials_for_restriction(&mut effects);
        } else if connectivity == NetworkConnectivity::Online {
            self.router.reset_cooldowns_on_network_change();
        }
        self.absorb_effects(effects);
        self.schedule_ranked_eligible_hosts(eligible, now_ms);
        if connectivity == NetworkConnectivity::Offline {
            self.on_hub_failover_paused(now_ms);
        } else if connectivity == NetworkConnectivity::Online {
            self.on_hub_failover_online(now_ms);
        }
    }

    pub fn on_network_path_changed(&mut self, now_ms: u64) {
        self.ticked_at_ms = None;
        self.observe_time(now_ms);
        let mut effects = GovernorEffects::default();
        self.router.reset_cooldowns_on_network_change();
        let eligible = self.governor.on_network_path_changed(now_ms, &mut effects);
        self.absorb_effects(effects);
        self.schedule_ranked_eligible_hosts(eligible, now_ms);
        self.on_hub_failover_online(now_ms);
    }

    pub fn on_background_quiesce(&mut self, now_ms: u64) {
        self.ticked_at_ms = None;
        self.observe_time(now_ms);
        let mut effects = GovernorEffects::default();
        self.governor.on_background_quiesce(now_ms, &mut effects);
        self.absorb_effects(effects);
    }

    pub(crate) fn observe_time(&mut self, now_ms: u64) {
        self.last_now_ms = self.last_now_ms.max(now_ms);
    }

    pub fn drain_events(&mut self, max_bytes: u64) -> SupervisorEventBatch {
        self.events.drain(max_bytes)
    }

    pub fn take_commands(&mut self) -> Vec<SupervisorCommand> {
        self.commands.drain(..).collect()
    }

    pub fn host_state(&self, environment_id: &str) -> GovernorHostState {
        self.governor.host_state(environment_id)
    }

    pub fn connection_status(&self, environment_id: &str) -> ConnectionStatus {
        self.governor
            .host_state(environment_id)
            .to_connection_status(self.governor.is_revoked(environment_id))
    }

    pub fn subscriptions_frozen(&self) -> bool {
        self.governor.subscriptions_frozen()
    }

    pub fn lifecycle_phase(&self) -> AppLifecyclePhase {
        self.governor.lifecycle()
    }

    pub fn active_socket_count(&self) -> u32 {
        self.governor.active_socket_count()
    }

    pub fn pending_events(&self) -> u64 {
        self.events.pending_count()
    }

    pub fn event_revision(&self) -> u64 {
        self.events.revision()
    }

    pub fn stats(&self) -> SupervisorStats {
        SupervisorStats {
            catalog_revision: self.catalog.revision(),
            event_revision: self.events.revision(),
            pending_events: self.events.pending_count(),
            active_sockets: self.governor.active_socket_count(),
            stale_socket_events_dropped: self.stale_socket_events_dropped,
            background_redials_suppressed: self.governor.background_redials_suppressed,
            keepalive_pings_skipped: self.governor.keepalive_pings_skipped,
            keepalive_pings_sent: self.governor.keepalive_pings_sent,
            failovers_triggered: self.failovers_triggered,
            circuit_opens: self.governor.circuit_opens,
            overflow_resyncs: self.events.overflow_resyncs(),
        }
    }

    /// Deduplicated teardown when a host is removed from the catalog (single close per socket).
    fn teardown_removed_host(&mut self, environment_id: &str) {
        self.observed_links.remove(environment_id);
        self.hub_candidate_overrides.remove(environment_id);
        self.interest_folder.on_host_removed(environment_id);
        let mut effects = GovernorEffects::default();
        self.governor.remove_host(environment_id, &mut effects);
        let already_closing: BTreeSet<String> = effects
            .commands
            .iter()
            .filter_map(|cmd| match cmd {
                SupervisorCommand::CloseSocket { socket_id, .. } => Some(socket_id.clone()),
                _ => None,
            })
            .collect();
        for socket_id in self.router.clear_host(environment_id) {
            if !already_closing.contains(&socket_id) {
                effects.commands.push(SupervisorCommand::CloseSocket {
                    environment_id: environment_id.to_owned(),
                    socket_id,
                    reason: SocketEvictionReason::HostRemoved,
                });
            }
        }
        self.absorb_effects(effects);
    }
}

pub(crate) fn validate_route_candidates(
    candidates: &[RouteCandidate],
) -> Result<(), SupervisorError> {
    for candidate in candidates {
        if candidate.route_id.trim().is_empty() || candidate.route_id.len() > MAX_ROUTE_ID_BYTES {
            return Err(SupervisorError::InvalidInput {
                field: "route_id".into(),
                reason: format!("must be 1..={MAX_ROUTE_ID_BYTES} bytes"),
            });
        }
        if candidate.endpoint.trim().is_empty()
            || candidate.endpoint.len() > MAX_ROUTE_ENDPOINT_BYTES
        {
            return Err(SupervisorError::InvalidInput {
                field: "endpoint".into(),
                reason: format!("must be 1..={MAX_ROUTE_ENDPOINT_BYTES} bytes"),
            });
        }
    }
    Ok(())
}

pub(crate) fn candidates_from_catalog(host: &CatalogHostEntry) -> Vec<RouteCandidate> {
    let mut out = Vec::new();
    for hint in &host.direct_addresses {
        let endpoint = if hint.address.contains(':') {
            format!("[{}]:{}", hint.address, hint.port)
        } else {
            format!("{}:{}", hint.address, hint.port)
        };
        out.push(RouteCandidate {
            route_id: format!("direct:{endpoint}"),
            route_kind: hint.route_kind,
            endpoint,
            rtt_estimate_ms: None,
        });
    }
    let relay_kind = match host.connection_kind {
        MachineConnectionKind::Pen => Some(RouteKind::PenRelay),
        MachineConnectionKind::CloudRelay => Some(RouteKind::CloudRelay),
        MachineConnectionKind::DirectLan | MachineConnectionKind::Tailscale => None,
    };
    if let Some(route_kind) = relay_kind {
        out.push(RouteCandidate {
            route_id: format!("relay:{}", host.environment_id),
            route_kind,
            endpoint: format!("relay://{}", host.environment_id),
            rtt_estimate_ms: None,
        });
    }
    out
}
