//! `machine.placement`: ranks this machine and its bound machines for a workload.

use super::*;

/// Rank placement candidates via [score_and_rank_candidates].
pub fn select_placement_target(
    candidates: &[PlacementCandidate],
    reqs: &PlacementRequirements,
) -> PlacementRanking {
    score_and_rank_candidates(candidates, reqs)
}

/// A bound remote machine as a placement candidate. `online`: its fleet row is Online
/// (PenLinks::fleet_machines, as `host.status` ranks). A machine that went offline, whose host
/// stopped answering or that needs an update is unreachable even while its last status is still
/// cached, so placement moves on to the next eligible machine instead of its stale numbers.
pub fn remote_placement_candidate(
    device_id: String,
    cached: Option<goat2_host_peer::peer::PeerHostStatus>,
    online: bool,
    connected: bool,
    drain_state: DrainState,
    relayed: bool,
) -> PlacementCandidate {
    let Some(remote) = cached else {
        let reachable = connected && online;
        return PlacementCandidate {
            host_key: Some(device_id),
            reachable,
            compatible: reachable,
            drain_state,
            pressure_level: None,
            load_per_core: None,
            running: 0,
            pending: 0,
            heavy_slots: 0,
            max_threads: None,
            memory_free_ratio: None,
            disk_available_bytes: None,
            platform_os: None,
            providers: Vec::new(),
            relayed,
        };
    };
    let mem_free = remote.sample.as_ref().and_then(|s| {
        if s.memory_total_bytes > 0 {
            let free = s.memory_total_bytes.saturating_sub(s.memory_used_bytes);
            Some((free as f64 / s.memory_total_bytes as f64).clamp(0.0, 1.0))
        } else {
            None
        }
    });
    PlacementCandidate {
        host_key: Some(device_id),
        reachable: online,
        compatible: true,
        drain_state,
        pressure_level: remote
            .pressure
            .as_ref()
            .map(|p| p.level.clone())
            .or_else(|| remote.sample.as_ref().map(|s| s.pressure.level.clone())),
        load_per_core: remote
            .sample
            .as_ref()
            .and_then(|s| s.load_per_core)
            .or_else(|| remote.pressure.as_ref().and_then(|p| p.load_per_core))
            .or_else(|| {
                remote
                    .sample
                    .as_ref()
                    .map(goat2_fleet::placement::cpu_as_load)
            }),
        running: remote
            .admission
            .as_ref()
            .map(|a| a.running)
            .unwrap_or(remote.threads.running),
        pending: remote
            .admission
            .as_ref()
            .map(|a| a.waiting)
            .unwrap_or(remote.threads.queued),
        heavy_slots: remote.sample.as_ref().map_or(0, |s| s.heavy_slots),
        max_threads: remote.admission.as_ref().and_then(|a| a.max_runs),
        memory_free_ratio: mem_free,
        disk_available_bytes: remote
            .sample
            .as_ref()
            .map(|s| s.disk.available_bytes)
            .or_else(|| remote.disk.as_ref().map(|d| d.available_bytes)),
        platform_os: Some(remote.platform),
        providers: remote
            .providers
            .into_iter()
            .map(|p| PlacementProvider {
                instance_id: p.instance_id,
                driver: p.driver,
                active: p.enabled && p.installed && p.status == ServerProviderState::Ready,
            })
            .collect(),
        relayed,
    }
}

/// `machine.placement`: rank eligible local and remote fleet machines for workload placement.
pub async fn placement(host: &Host, _caller: &Caller, args: MachinePlacementArgs) -> SurfaceResult {
    observe_local_active_runs(host);

    let mut candidates = Vec::new();
    let local_machine = WsHost::this_machine(host);
    let local_node_id = local_machine.as_ref().map(|m| m.node_id.clone());
    let local_status = WsHost::host_status(host);
    let local_active_work = *host.watch_active_runs().borrow();
    let local_fleet_sample = WsHost::fleet(host).and_then(Result::ok).and_then(|snap| {
        local_node_id.as_deref().and_then(|id| {
            snap.machines
                .into_iter()
                .find(|m| m.status.machine.node_id == id)
                .and_then(|m| m.sample)
        })
    });
    let local_drain = local_node_id
        .as_deref()
        .map(|id| machine_drain_state(host, id))
        .unwrap_or(DrainState::Active);
    let local_providers: Vec<PlacementProvider> = host
        .provider_registry()
        .current()
        .unwrap_or_default()
        .into_iter()
        .map(|p| PlacementProvider {
            instance_id: p.instance_id.as_str().to_owned(),
            driver: p.driver,
            active: p.enabled && p.probe.installed && p.probe.status == ServerProviderState::Ready,
        })
        .collect();
    let local_mem_free = local_fleet_sample.as_ref().and_then(|s| {
        if s.memory_total_bytes > 0 {
            let free = s.memory_total_bytes.saturating_sub(s.memory_used_bytes);
            Some((free as f64 / s.memory_total_bytes as f64).clamp(0.0, 1.0))
        } else {
            None
        }
    });
    candidates.push(PlacementCandidate {
        host_key: None,
        reachable: true,
        compatible: true,
        drain_state: local_drain,
        pressure_level: local_status.as_ref().map(|s| s.pressure.level.clone()),
        load_per_core: local_fleet_sample
            .as_ref()
            .and_then(|s| s.load_per_core)
            .or_else(|| local_status.as_ref().and_then(|s| s.pressure.load_per_core))
            .or_else(|| {
                local_fleet_sample
                    .as_ref()
                    .map(goat2_fleet::placement::cpu_as_load)
            }),
        running: local_status
            .as_ref()
            .map(|s| s.admission.running)
            .unwrap_or(0),
        pending: local_status
            .as_ref()
            .map(|s| s.admission.waiting)
            .unwrap_or(0),
        heavy_slots: local_status.as_ref().map_or_else(
            || u32::try_from(local_active_work).unwrap_or(u32::MAX),
            |s| goat2_fleet::heavy_slots(local_active_work, &s.admission),
        ),
        max_threads: local_status.as_ref().and_then(|s| s.admission.max_runs),
        memory_free_ratio: local_mem_free,
        disk_available_bytes: local_fleet_sample
            .as_ref()
            .map(|s| s.disk.available_bytes)
            .or_else(|| local_status.as_ref().map(|s| s.disk.available_bytes)),
        platform_os: Some(std::env::consts::OS.to_owned()),
        providers: local_providers,
        relayed: false,
    });

    let pen_links = host.mesh_state().pen_links();
    if let Some(links) = pen_links {
        // Reachable means online in the fleet snapshot (as host.status ranks): a machine that went
        // away keeps its last status cached, but it is no longer offered.
        let online: std::collections::HashSet<String> = links
            .fleet_machines()
            .into_iter()
            .filter(|m| m.status.state == goat2_contracts::MachineState::Online)
            .map(|m| m.status.machine.node_id)
            .collect();
        for (pen_node_id, device_id, _name) in links.bound_members() {
            if local_node_id.as_deref() == Some(device_id.as_str()) {
                continue;
            }
            // A machine this hub hides (#4438) is not offered for placement.
            if links.machine_hidden(&device_id) {
                continue;
            }
            let drain_state = machine_drain_state(host, &device_id);
            let active_path = links.active_path_for_node(&pen_node_id);
            // A connected link is reachable whether or not Pen named its route (an older Pen names none).
            let connected = links.is_member_connected(&pen_node_id);
            let cached = links.cached_host_status(&device_id);
            let relayed = active_path == Some(MachinePath::Relay)
                || cached
                    .as_ref()
                    .and_then(|c| c.relay_telemetry.as_ref())
                    .is_some_and(|r| r.relayed_connections > 0 && r.direct_connections == 0);
            let candidate = remote_placement_candidate(
                device_id.clone(),
                cached,
                online.contains(&device_id),
                connected,
                drain_state,
                relayed,
            );
            candidates.push(candidate);
        }
    }

    let reqs = PlacementRequirements {
        platform: args.platform,
        provider_instance_id: args.provider_instance_id,
        driver: args.driver,
        min_disk_bytes: args.min_disk_bytes,
        prefer_direct: args.prefer_direct.unwrap_or(true),
    };
    let ranking = select_placement_target(&candidates, &reqs);
    let out_map = ranking.to_json();
    let mut out = Value::Object(out_map);
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}
