//! This host's peer status snapshot (moved from goat2-host `ws/peer.rs`, PART_HOT Wave 2 W2-ports): the
//! peer router and the MCP `host.status` / `scheduler.status` paths build it from a `WsHost`.

use goat2_fleet::RelayTrafficCounters;
use goat2_fleet::admission::DrainState;

pub use goat2_host_peer::access::PeerAccess;
pub use goat2_host_peer::peer::*;

use crate::api::WsHost;

/// Build this host's live [PeerHostStatus] snapshot from [WsHost] state without an explicit
/// drain registry or peer access gate (`drain_state` is left `None` rather than fabricated as
/// `Active`; peer and MCP handlers pass the authoritative state from [PeerAccess::drain_state] or
/// [crate::control::machine::MachineDrainRegistry]).
pub fn build_peer_host_status(
    host: &dyn WsHost,
    machine: goat2_contracts::MachineRef,
) -> PeerHostStatus {
    build_peer_host_status_with_telemetry(host, machine, None, None)
}

/// Build this host's live [PeerHostStatus] snapshot with explicit cordon/drain state and relay
/// telemetry counters.
pub fn build_peer_host_status_with_telemetry(
    host: &dyn WsHost,
    machine: goat2_contracts::MachineRef,
    drain_state: Option<DrainState>,
    relay_telemetry: Option<RelayTrafficCounters>,
) -> PeerHostStatus {
    let status = host.host_status();
    let local_fleet = host.fleet().and_then(|res| res.ok()).and_then(|snap| {
        snap.machines
            .into_iter()
            .find(|m| m.status.machine.node_id == machine.node_id)
    });
    let mut threads = PeerThreadCounts::default();
    for card in host.store().cards() {
        if card.archived_at.is_some() {
            continue;
        }
        let is_subagent = card.kind == goat2_contracts::ThreadKind::Worker || card.parent.is_some();
        if is_subagent {
            if card.status == goat2_contracts::ThreadStatus::Running || card.active_run_id.is_some()
            {
                threads.subagents_running = threads.subagents_running.saturating_add(1);
            }
            continue;
        }
        match card.status {
            goat2_contracts::ThreadStatus::NeedsYou => {
                threads.waiting = threads.waiting.saturating_add(1);
            }
            goat2_contracts::ThreadStatus::Running => {
                threads.running = threads.running.saturating_add(1);
            }
            goat2_contracts::ThreadStatus::Queued => {
                threads.queued = threads.queued.saturating_add(1);
            }
            _ => {}
        }
    }
    // A host nobody subscribed to (headless) has not checked its providers yet: asking its status starts the checks,
    // once, so the next status names them (#5517: host.status { host } left `providers` out of a headless Mac).
    let current = host.current_providers().or_else(|| {
        drop(host.watch_providers());
        None
    });
    let providers = current
        .unwrap_or_default()
        .into_iter()
        .map(|entry| PeerProviderSummary {
            instance_id: entry.instance_id.as_str().to_owned(),
            driver: entry.driver,
            display_name: entry.display_name,
            enabled: entry.enabled,
            status: entry.probe.status,
            installed: entry.probe.installed,
            needs: PeerProviderNeed::of(entry.enabled, &entry.probe),
            usage: entry.usage,
        })
        .collect();
    let (tailscale_ipv4, tailscale_dns_name) = goat2_fleet::naming::cached_self_tailscale();
    PeerHostStatus {
        machine,
        server_version: goat2_host_kit::build_info::version(),
        platform: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        collected_at: crate::util::now_rfc3339(),
        protocol_version: MESH_PROTOCOL,
        min_protocol_version: MESH_MIN_PROTOCOL,
        capabilities: MESH_CAPABILITIES.iter().map(|c| (*c).to_owned()).collect(),
        pressure: status.as_ref().map(|s| s.pressure.clone()),
        disk: status.as_ref().map(|s| s.disk.clone()),
        admission: status.as_ref().map(|s| s.admission.clone()),
        sample: local_fleet.as_ref().and_then(|f| f.sample.clone()),
        work: local_fleet.and_then(|f| f.work),
        threads,
        providers,
        provider_routes: status
            .as_ref()
            .map(|s| s.provider_routes.clone())
            .unwrap_or_default(),
        relay_telemetry: relay_telemetry.map(Box::new),
        drain_state,
        auto_update: host.auto_update_state(),
        live_heads: host.live_heads_poke(),
        tailscale_ipv4,
        tailscale_dns_name,
    }
}
