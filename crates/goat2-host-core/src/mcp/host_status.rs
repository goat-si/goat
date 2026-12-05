//! `host.status` (`goat_host_status`) MCP handler: live local metrics/capacity/placement and
//! remote Pen 2 host status RPC.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{MachineRef, ServerProviderState};
use goat2_fleet::RelayTrafficCounters;
use goat2_fleet::admission::DrainState;
use goat2_fleet::placement::{PlacementCandidate, PlacementProvider, PlacementRequirements};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use crate::api::{ErrorCode, HostStatusArgs, HostStatusPlacementArgs, SurfaceResult, WsHost};
use crate::control::machine::{
    machine_drain_state, observe_local_active_runs, relay_telemetry_json,
};
use crate::core::Host;
use crate::pen_links::PeerStatusError;
use crate::ws::peer::{
    MESH_MIN_PROTOCOL, MESH_PROTOCOL, PeerHostStatus, build_peer_host_status_with_telemetry,
};

/// Maximum concurrent Pen 2 peer RPCs during a `host.status` fan-out.
const MAX_FANOUT_CONCURRENCY: usize = 8;

/// Maximum remote peers queried live in one fan-out (the rest are listed from their last known status).
const MAX_FANOUT_REMOTES: usize = 32;

/// A bound mesh member: (Pen node id, device id, name).
type Member = (String, String, String);

/// Threads running plus waiting on a member's last known status; None when it was never seen.
fn member_load(cached: Option<&PeerHostStatus>) -> Option<u32> {
    cached.map(|status| {
        let (running, waiting) = status
            .admission
            .as_ref()
            .map(|a| (a.running, a.waiting))
            .unwrap_or((status.threads.running, status.threads.waiting));
        running.saturating_add(waiting)
    })
}

/// What the fan-out knows about a member before asking it: its last known load, and (for placement) its rank when
/// the placement ranker is run over every member's last known status (None: not eligible on that status).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KnownMember {
    load: u32,
    placement_rank: Option<usize>,
}

/// Which members a fan-out queries live (at most cap) and which it lists from their last known status. Without
/// placement the busiest machines come first (threads running or waiting, most first), so the machines doing work are
/// the ones queried. With placement the members the placement ranker (the same one that ranks the live answers)
/// finds eligible on their last known status come first in its rank order, then never-seen ones, then the rest, so a
/// suitable machine past the first cap is not passed over for offline, drained, overloaded or unsuitable ones. Ties
/// keep device-id order.
fn fanout_plan(
    members: Vec<Member>,
    known: impl Fn(&str) -> Option<KnownMember>,
    placement: bool,
    cap: usize,
) -> (Vec<Member>, Vec<Member>) {
    let mut ranked: Vec<(Option<KnownMember>, Member)> =
        members.into_iter().map(|m| (known(&m.1), m)).collect();
    ranked.sort_by(|(a, am), (b, bm)| {
        let order = if placement {
            let group = |k: &Option<KnownMember>| match k {
                Some(KnownMember {
                    placement_rank: Some(rank),
                    ..
                }) => (0, *rank),
                None => (1, 0),
                Some(_) => (2, 0),
            };
            group(a)
                .cmp(&group(b))
                .then(a.map(|k| k.load).cmp(&b.map(|k| k.load)))
        } else {
            b.map_or(0, |k| k.load).cmp(&a.map_or(0, |k| k.load))
        };
        order.then_with(|| am.1.cmp(&bm.1))
    });
    let mut queried: Vec<Member> = ranked.into_iter().map(|(_, m)| m).collect();
    let listed = if queried.len() > cap {
        queried.split_off(cap)
    } else {
        Vec::new()
    };
    (queried, listed)
}

/// Overall fan-out wall-clock budget so dead/slow peers never stall callers.
const FANOUT_TOTAL_BUDGET: Duration = Duration::from_secs(5);

/// Cap providers serialized per host entry to keep responses compact.
const MAX_PROVIDERS_PER_HOST: usize = 16;

/// Execute `host.status` for local, single remote (`host`), or mesh fan-out, with optional placement ranking.
pub async fn execute(host: &Host, args: HostStatusArgs) -> SurfaceResult {
    if args.local == Some(true) && args.host.is_some() {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_arguments",
            "local cannot be combined with host",
            false,
        );
    }

    // Single targeted host mode.
    if let Some(target_raw) = args.host.as_deref() {
        let target = target_raw.trim();
        if target.is_empty()
            || target.encode_utf16().count() > 256
            || target.chars().any(char::is_control)
        {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_arguments",
                "host must be a non-empty machine identifier",
                false,
            );
        }

        let local_machine = WsHost::this_machine(host);
        if target.eq_ignore_ascii_case("local")
            || local_machine.as_ref().is_some_and(|m| m.node_id == target)
        {
            let local_status = build_local_status(host).await;
            let local_drain = local_status
                .drain_state
                .unwrap_or_else(|| machine_drain_state(host, &local_status.machine.node_id));
            let entries = vec![entry_from_peer_status(
                None,
                &local_status,
                None,
                local_drain,
                None,
            )];
            return build_response(entries, args.placement.as_ref());
        }

        let links = host.inner.pen_links.lock().expect("pen links").clone();
        let Some(links) = links else {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "remote_hosts_unavailable",
                "Remote machines over Pen 2 are not available on this host",
                false,
            );
        };

        let (pen_node_id, device_id) = match links.resolve_host_target(target) {
            Ok(resolved) => resolved,
            Err(PeerStatusError::NotFound) => {
                return SurfaceResult::err(
                    ErrorCode::NotFound,
                    "machine_not_found",
                    "No authorized remote machine matches the requested host",
                    false,
                );
            }
            Err(PeerStatusError::Ambiguous) => {
                return SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "ambiguous_host",
                    "More than one remote machine matches that name; pass the device id",
                    false,
                );
            }
            Err(_) => {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "remote_hosts_unavailable",
                    "Remote host lookup failed",
                    true,
                );
            }
        };

        let entry = match links
            .fetch_host_status_for_member(&pen_node_id, &device_id)
            .await
        {
            Ok(remote_status) => {
                let compat = compatibility_for(&remote_status);
                let local_drain = machine_drain_state(host, &device_id);
                let relay = links.relay_counters_for_device(&device_id);
                entry_from_peer_status(
                    Some(&device_id),
                    &remote_status,
                    Some(compat),
                    local_drain,
                    Some(relay),
                )
            }
            Err(PeerStatusError::IdentityMismatch) => {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "machine_identity_mismatch",
                    "Remote machine failed Pen 2 identity verification",
                    false,
                );
            }
            Err(PeerStatusError::NotFound) => {
                return SurfaceResult::err(
                    ErrorCode::NotFound,
                    "machine_not_found",
                    "Remote machine is no longer a member of this mesh",
                    false,
                );
            }
            Err(PeerStatusError::VersionMismatch) => unsupported_entry(
                &device_id,
                "incompatible",
                "incompatible mesh protocol version",
            ),
            Err(PeerStatusError::Unsupported(message)) => {
                unsupported_entry(&device_id, "degraded", &message)
            }
            Err(PeerStatusError::Unreachable(message)) => unreachable_entry(
                &device_id,
                links.cached_host_status(&device_id).as_ref(),
                &message,
            ),
            Err(PeerStatusError::Ambiguous) => {
                return SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "ambiguous_host",
                    "Ambiguous remote host",
                    false,
                );
            }
        };
        return build_response(vec![entry], args.placement.as_ref());
    }

    // Local entry (always first).
    let local_status = build_local_status(host).await;
    let local_drain = local_status
        .drain_state
        .unwrap_or_else(|| machine_drain_state(host, &local_status.machine.node_id));
    let mut entries = vec![entry_from_peer_status(
        None,
        &local_status,
        None,
        local_drain,
        None,
    )];

    // Fan-out to bound Pen 2 mesh members unless `local: true`, with strict concurrency,
    // response-size cap, and overall wall-clock budget.
    let pen_links = if args.local != Some(true) {
        host.inner.pen_links.lock().expect("pen links").clone()
    } else {
        None
    };
    let mut not_queried: usize = 0;
    if let Some(links) = pen_links {
        let members: Vec<Member> = links
            .bound_members()
            .into_iter()
            .filter(|(_, device_id, _)| local_status.machine.node_id != *device_id)
            .collect();
        // Placement order from the ranker itself, run over every member's last known status (online now per the
        // fleet snapshot; unlinked machines are probed every 15 s), so the live slots go to machines it would pick.
        let online: std::collections::HashSet<String> = links
            .fleet_machines()
            .into_iter()
            .filter(|m| m.status.state == goat2_contracts::MachineState::Online)
            .map(|m| m.status.machine.node_id)
            .collect();
        let cached: std::collections::HashMap<String, PeerHostStatus> = members
            .iter()
            .filter_map(|(_, device_id, _)| {
                links
                    .cached_host_status(device_id)
                    .map(|status| (device_id.clone(), status))
            })
            .collect();
        let placement_ranks: std::collections::HashMap<String, usize> = match &args.placement {
            Some(reqs) => {
                let candidates: Vec<PlacementCandidate> = cached
                    .iter()
                    .map(|(device_id, status)| {
                        let mut candidate = entry_from_peer_status(
                            Some(device_id),
                            status,
                            Some(compatibility_for(status)),
                            machine_drain_state(host, device_id),
                            None,
                        )
                        .candidate;
                        candidate.reachable = online.contains(device_id);
                        candidate
                    })
                    .collect();
                crate::control::machine::select_placement_target(
                    &candidates,
                    &placement_requirements(reqs),
                )
                .eligible
                .into_iter()
                .filter_map(|r| r.host_key.map(|key| (key, r.rank)))
                .collect()
            }
            None => std::collections::HashMap::new(),
        };
        let (members, listed) = fanout_plan(
            members,
            |device_id| {
                let status = cached.get(device_id)?;
                Some(KnownMember {
                    load: member_load(Some(status)).unwrap_or(0),
                    placement_rank: placement_ranks.get(device_id).copied(),
                })
            },
            args.placement.is_some(),
            MAX_FANOUT_REMOTES,
        );
        not_queried = listed.len();
        let sem = Arc::new(Semaphore::new(MAX_FANOUT_CONCURRENCY));
        let deadline = tokio::time::Instant::now() + FANOUT_TOTAL_BUDGET;
        let mut futures = Vec::with_capacity(members.len());
        for (pen_node_id, device_id, _name) in members {
            let links = links.clone();
            let sem = sem.clone();
            futures.push(async move {
                let res = match tokio::time::timeout_at(deadline, sem.acquire_owned()).await {
                    Ok(Ok(_permit)) => match tokio::time::timeout_at(
                        deadline,
                        links.fetch_host_status_for_member(&pen_node_id, &device_id),
                    )
                    .await
                    {
                        Ok(res) => res,
                        Err(_) => Err(PeerStatusError::Unreachable(
                            "host.status fan-out budget exceeded".into(),
                        )),
                    },
                    _ => Err(PeerStatusError::Unreachable(
                        "host.status fan-out budget exceeded".into(),
                    )),
                };
                let cached = links.cached_host_status(&device_id);
                let relay = links.relay_counters_for_device(&device_id);
                (device_id, res, cached, relay)
            });
        }
        let results = futures_util::future::join_all(futures).await;
        for (device_id, res, cached, relay) in results {
            let entry = match res {
                Ok(remote_status) => {
                    let compat = compatibility_for(&remote_status);
                    let local_drain = machine_drain_state(host, &device_id);
                    entry_from_peer_status(
                        Some(&device_id),
                        &remote_status,
                        Some(compat),
                        local_drain,
                        Some(relay),
                    )
                }
                Err(PeerStatusError::VersionMismatch) => unsupported_entry(
                    &device_id,
                    "incompatible",
                    "incompatible mesh protocol version",
                ),
                Err(PeerStatusError::Unsupported(message)) => {
                    unsupported_entry(&device_id, "degraded", &message)
                }
                Err(PeerStatusError::IdentityMismatch) => unreachable_entry(
                    &device_id,
                    None,
                    "remote machine failed Pen 2 identity verification",
                ),
                Err(PeerStatusError::Unreachable(message)) => {
                    unreachable_entry(&device_id, cached.as_ref(), &message)
                }
                Err(PeerStatusError::NotFound | PeerStatusError::Ambiguous) => continue,
            };
            entries.push(entry);
        }
        // Every member past the live budget is still listed (fleet of 100: none silently dropped).
        for (_, device_id, name) in listed {
            let cached = links.cached_host_status(&device_id);
            entries.push(listed_entry(&device_id, &name, cached.as_ref()));
        }
    }

    build_response_with_truncation(entries, args.placement.as_ref(), not_queried)
}

async fn build_local_status(host: &Host) -> PeerHostStatus {
    observe_local_active_runs(host);
    let machine = WsHost::this_machine(host).unwrap_or_else(|| MachineRef {
        node_id: "local".to_owned(),
        name: goat2_fleet::label::machine_label(),
    });
    let drain_state = machine_drain_state(host, &machine.node_id);
    let relay_telemetry = host
        .inner
        .pen_links
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .map(|links| links.aggregate_relay_counters());
    let mut updates = host.watch_pressure();
    let mut status = build_peer_host_status_with_telemetry(
        host,
        machine,
        Some(drain_state.clone()),
        relay_telemetry.clone(),
    );
    // The background sampler is the sole reader. Give its first resource sample a bounded
    // opportunity to arrive; a blocked sampler must never stall host.status indefinitely.
    if status.sample.is_none() && !host.has_resource_reading() {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(1), async {
            while !host.has_resource_reading() {
                if updates.changed().await.is_err() {
                    break;
                }
            }
        })
        .await;
        status = build_peer_host_status_with_telemetry(
            host,
            status.machine.clone(),
            Some(drain_state),
            relay_telemetry,
        );
    }

    if status.sample.is_none()
        && let (Some(reading), Some(hs)) = (host.latest_fleet_reading(), WsHost::host_status(host))
    {
        status.sample = goat2_fleet::host_sample(&reading, hs.pressure, hs.disk, hs.admission).map(
            |mut sample| {
                sample.folders_not_responding = hs.folders_not_responding;
                sample
            },
        );
    }

    status
}

fn compatibility_for(remote: &PeerHostStatus) -> &'static str {
    let ours = MESH_MIN_PROTOCOL..=MESH_PROTOCOL;
    let theirs = remote.min_protocol_version..=remote.protocol_version;
    if ours.start() > theirs.end() || theirs.start() > ours.end() {
        "incompatible"
    } else if remote.capabilities.iter().any(|c| c == "host_status") {
        "compatible"
    } else {
        "degraded"
    }
}

struct EvaluatedEntry {
    json: Value,
    candidate: PlacementCandidate,
    /// False for a member listed from its last known status without a live query: it is shown, never ranked for
    /// placement (nothing about it was checked in this call).
    queried: bool,
}

fn effective_drain_state(
    local_override: DrainState,
    remote_reported: Option<DrainState>,
) -> DrainState {
    if local_override != DrainState::Active {
        local_override
    } else {
        remote_reported.unwrap_or(DrainState::Active)
    }
}

fn effective_relay_telemetry(
    local_counters: Option<RelayTrafficCounters>,
    remote_reported: Option<&RelayTrafficCounters>,
) -> Option<RelayTrafficCounters> {
    match (local_counters, remote_reported) {
        (Some(mut local), Some(remote)) => {
            // Never let an unverified remote self-report mark a locally direct link as relayed.
            if local.relayed_connections > 0 && local.active_relay_url.is_none() {
                local.active_relay_url = remote.active_relay_url.clone();
            }
            Some(local)
        }
        (Some(local), None) => Some(local),
        (None, Some(remote)) => Some(remote.clone()),
        (None, None) => None,
    }
}

fn entry_from_peer_status(
    host_id: Option<&str>,
    status: &PeerHostStatus,
    compatibility: Option<&'static str>,
    local_drain_override: DrainState,
    local_relay_counters: Option<RelayTrafficCounters>,
) -> EvaluatedEntry {
    let drain_state = effective_drain_state(local_drain_override, status.drain_state);
    let relay_telemetry =
        effective_relay_telemetry(local_relay_counters, status.relay_telemetry.as_deref());

    let metrics = metrics_json(status);
    let mut obj = serde_json::Map::new();
    obj.insert("host".into(), host_id.map_or(Value::Null, |h| json!(h)));
    obj.insert("machine".into(), json!(status.machine));
    obj.insert("reachability".into(), json!("reachable"));
    obj.insert("serverVersion".into(), json!(status.server_version));
    obj.insert("drainState".into(), json!(drain_state.as_str()));
    if let Some(ref relay) = relay_telemetry {
        obj.insert("relayTelemetry".into(), relay_telemetry_json(relay));
    }
    obj.insert(
        "protocol".into(),
        json!({
            "protocolVersion": status.protocol_version,
            "minProtocolVersion": status.min_protocol_version,
            "capabilities": status.capabilities,
        }),
    );
    if let Some(compat) = compatibility {
        obj.insert("compatibility".into(), json!(compat));
        if status.server_version != goat2_host_kit::build_info::version() {
            obj.insert("versionMismatch".into(), json!(true));
        }
    }
    if let Some(pressure) = &status.pressure {
        obj.insert("pressure".into(), json!(pressure));
    }
    obj.insert("metrics".into(), metrics);

    let memory_free_ratio = status.sample.as_ref().and_then(|s| {
        (s.memory_total_bytes > 0).then(|| {
            let free = s.memory_total_bytes.saturating_sub(s.memory_used_bytes);
            free as f64 / s.memory_total_bytes as f64
        })
    });
    let disk_available_bytes = status
        .disk
        .as_ref()
        .map(|d| d.available_bytes)
        .or_else(|| status.sample.as_ref().map(|s| s.disk.available_bytes));
    let load_per_core = status
        .sample
        .as_ref()
        .and_then(|s| s.load_per_core)
        .or_else(|| status.pressure.as_ref().and_then(|p| p.load_per_core))
        .or_else(|| {
            status
                .sample
                .as_ref()
                .map(goat2_fleet::placement::cpu_as_load)
        });
    let running = status
        .admission
        .as_ref()
        .map(|a| a.running)
        .unwrap_or(status.threads.running);
    let pending = status
        .admission
        .as_ref()
        .map(|a| a.waiting)
        .unwrap_or(status.threads.queued);
    let max_threads = status
        .sample
        .as_ref()
        .and_then(|s| s.max_threads)
        .or_else(|| status.admission.as_ref().and_then(|a| a.max_runs));
    let providers = status
        .providers
        .iter()
        .map(|p| PlacementProvider {
            instance_id: p.instance_id.clone(),
            driver: p.driver.clone(),
            active: p.enabled && p.status != ServerProviderState::Disabled,
        })
        .collect();
    let relayed = relay_telemetry
        .as_ref()
        .is_some_and(RelayTrafficCounters::is_relayed);

    EvaluatedEntry {
        json: Value::Object(obj),
        candidate: PlacementCandidate {
            host_key: host_id.map(str::to_owned),
            reachable: true,
            compatible: compatibility != Some("incompatible"),
            drain_state,
            pressure_level: status.pressure.as_ref().map(|p| p.level.clone()),
            load_per_core,
            running,
            pending,
            max_threads,
            memory_free_ratio,
            disk_available_bytes,
            platform_os: Some(status.platform.clone()),
            providers,
            relayed,
        },
        queried: true,
    }
}

fn unsupported_entry(host_id: &str, compatibility: &'static str, message: &str) -> EvaluatedEntry {
    EvaluatedEntry {
        json: json!({
            "host": host_id,
            "reachability": "unsupported",
            "compatibility": compatibility,
            "message": message,
        }),
        candidate: PlacementCandidate {
            host_key: Some(host_id.to_owned()),
            reachable: false,
            compatible: false,
            drain_state: DrainState::Active,
            pressure_level: None,
            load_per_core: None,
            running: 0,
            pending: 0,
            max_threads: None,
            memory_free_ratio: None,
            disk_available_bytes: None,
            platform_os: None,
            providers: Vec::new(),
            relayed: false,
        },
        queried: true,
    }
}

/// A member the fan-out did not query live (past [MAX_FANOUT_REMOTES]): named, with its last known running and waiting
/// counts, so an agent sees every machine of a 100-machine fleet and can ask one directly with host. It is never
/// ranked for placement (its candidate is only a placeholder).
fn listed_entry(host_id: &str, name: &str, cached: Option<&PeerHostStatus>) -> EvaluatedEntry {
    let mut obj = serde_json::Map::new();
    obj.insert("host".into(), json!(host_id));
    obj.insert(
        "machine".into(),
        cached.map_or_else(
            || json!({ "nodeId": host_id, "name": name }),
            |status| json!(status.machine),
        ),
    );
    obj.insert("reachability".into(), json!("not_queried"));
    obj.insert(
        "message".into(),
        json!("not queried in this fan-out; call host.status with host to query it"),
    );
    obj.insert("lastKnown".into(), json!(cached.is_some()));
    if let Some(status) = cached {
        let (running, waiting) = status
            .admission
            .as_ref()
            .map(|a| (a.running, a.waiting))
            .unwrap_or((status.threads.running, status.threads.waiting));
        obj.insert("running".into(), json!(running));
        obj.insert("waiting".into(), json!(waiting));
        obj.insert("serverVersion".into(), json!(status.server_version));
    }
    let mut entry = unsupported_entry(host_id, "unknown", "");
    entry.json = Value::Object(obj);
    entry.queried = false;
    entry
}

fn unreachable_entry(
    host_id: &str,
    cached: Option<&PeerHostStatus>,
    message: &str,
) -> EvaluatedEntry {
    let mut obj = serde_json::Map::new();
    obj.insert("host".into(), json!(host_id));
    obj.insert("reachability".into(), json!("unreachable"));
    obj.insert("message".into(), json!(message));
    if let Some(status) = cached {
        obj.insert("lastKnown".into(), json!(true));
        obj.insert("machine".into(), json!(status.machine));
        obj.insert("serverVersion".into(), json!(status.server_version));
        if let Some(ds) = status.drain_state {
            obj.insert("drainState".into(), json!(ds.as_str()));
        }
        if let Some(ref relay) = status.relay_telemetry {
            obj.insert("relayTelemetry".into(), relay_telemetry_json(relay));
        }
        obj.insert("metrics".into(), metrics_json(status));
    }
    EvaluatedEntry {
        json: Value::Object(obj),
        candidate: PlacementCandidate {
            host_key: Some(host_id.to_owned()),
            reachable: false,
            compatible: false,
            drain_state: cached
                .and_then(|s| s.drain_state)
                .unwrap_or(DrainState::Active),
            pressure_level: None,
            load_per_core: None,
            running: 0,
            pending: 0,
            max_threads: None,
            memory_free_ratio: None,
            disk_available_bytes: None,
            platform_os: None,
            providers: Vec::new(),
            relayed: false,
        },
        queried: true,
    }
}

fn metrics_json(status: &PeerHostStatus) -> Value {
    let capacity = match (&status.sample, &status.disk) {
        (Some(sample), _) => json!({
            "cpuPercent": sample.cpu_percent,
            "memoryUsedBytes": sample.memory_used_bytes,
            "memoryTotalBytes": sample.memory_total_bytes,
            "loadPerCore": sample.load_per_core,
            "disk": {
                "level": sample.disk.level,
                "availableBytes": sample.disk.available_bytes,
                "totalBytes": sample.disk.total_bytes,
            },
        }),
        (None, Some(disk)) => json!({
            "loadPerCore": status.pressure.as_ref().and_then(|p| p.load_per_core),
            "disk": {
                "level": disk.level,
                "availableBytes": disk.available_bytes,
                "totalBytes": disk.total_bytes,
            },
        }),
        (None, None) => Value::Null,
    };
    let mut metrics = serde_json::Map::new();
    metrics.insert("collectedAt".into(), json!(status.collected_at));
    metrics.insert(
        "platform".into(),
        json!({ "os": status.platform, "arch": status.arch }),
    );
    if !capacity.is_null() {
        metrics.insert("capacity".into(), capacity);
    }
    if let Some(admission) = &status.admission {
        metrics.insert(
            "admission".into(),
            json!({
                "running": admission.running,
                "waiting": admission.waiting,
                "maxRuns": admission.max_runs,
            }),
        );
    }
    metrics.insert("threads".into(), json!(status.threads));
    if !status.providers.is_empty() {
        let providers: Vec<_> = status
            .providers
            .iter()
            .take(MAX_PROVIDERS_PER_HOST)
            .collect();
        metrics.insert("providers".into(), json!(providers));
    }
    // P1 backlog 2026-12-03: whether each provider instance reaches the model endpoint it routes
    // through (a local model proxy that did not come back after a reboot shows as unreachable).
    if !status.provider_routes.is_empty() {
        metrics.insert("providerRoutes".into(), json!(status.provider_routes));
    }
    Value::Object(metrics)
}

fn build_response(
    entries: Vec<EvaluatedEntry>,
    placement: Option<&HostStatusPlacementArgs>,
) -> SurfaceResult {
    build_response_with_truncation(entries, placement, 0)
}

fn build_response_with_truncation(
    entries: Vec<EvaluatedEntry>,
    placement: Option<&HostStatusPlacementArgs>,
    not_queried: usize,
) -> SurfaceResult {
    let hosts_json: Vec<Value> = entries.iter().map(|e| e.json.clone()).collect();
    let mut out = serde_json::Map::new();
    out.insert("hosts".into(), Value::Array(hosts_json));
    if not_queried > 0 {
        // Listed in hosts with reachability "not_queried" (fleet of 100: no member is dropped).
        out.insert("notQueriedHosts".into(), json!(not_queried));
    }
    if let Some(reqs) = placement {
        let queried: Vec<&EvaluatedEntry> = entries.iter().filter(|e| e.queried).collect();
        out.insert("placement".into(), rank_placement(&queried, reqs));
    }
    SurfaceResult::ok(Value::Object(out))
}

fn placement_requirements(reqs: &HostStatusPlacementArgs) -> PlacementRequirements {
    PlacementRequirements {
        platform: reqs.platform.clone(),
        provider_instance_id: reqs.provider_instance_id.clone(),
        driver: reqs.driver.clone(),
        min_disk_bytes: None,
        prefer_direct: true,
    }
}

fn rank_placement(entries: &[&EvaluatedEntry], reqs: &HostStatusPlacementArgs) -> Value {
    let candidates: Vec<PlacementCandidate> = entries.iter().map(|e| e.candidate.clone()).collect();
    let placement_reqs = placement_requirements(reqs);
    let ranking = crate::control::machine::select_placement_target(&candidates, &placement_reqs);

    let ranked_json: Vec<Value> = ranking
        .eligible
        .iter()
        .map(|r| {
            json!({
                "rank": r.rank,
                "host": r.host_key,
                "score": r.score,
                "pressure": r.pressure_level,
                "loadPerCore": r.load_per_core,
                "running": r.running,
                "relayed": r.relayed,
            })
        })
        .collect();

    let skipped_json: Vec<Value> = ranking
        .skipped
        .iter()
        .map(|s| {
            let reasons: Vec<&'static str> = s.reasons.iter().map(|r| r.as_str()).collect();
            json!({
                "host": s.host_key,
                "reasons": reasons,
            })
        })
        .collect();

    let mut out = serde_json::Map::new();
    if let Some(rec) = ranking.recommended {
        out.insert("recommended".into(), rec.map_or(Value::Null, |h| json!(h)));
    }
    out.insert("eligible".into(), Value::Array(ranked_json));
    out.insert("skipped".into(), Value::Array(skipped_json));
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn local_status_uses_cached_metrics_before_machine_identity_is_ready() {
        use std::sync::Arc;
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn crate::store::ThreadStore> =
            Arc::new(crate::store::LaneAStore::open(dir.path()).unwrap().0);
        let opts = crate::core::HostOptions::new(
            dir.path().to_owned(),
            1,
            "ui-token".into(),
            dir.path().display().to_string(),
        );
        let host = Host::open(
            opts,
            store,
            Arc::new(crate::engine::fake::FakeEngine::new(
                crate::engine::fake::FakeScript::default(),
            )),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.pressure_reading(&crate::pressure::Sample {
            cpu_utilization: Some(0.25),
            memory_available_bytes: Some(75),
            memory_total_bytes: Some(100),
            ..Default::default()
        });
        let status = build_local_status(&host).await;
        let sample = status.sample.expect("cached metrics");
        assert_eq!(sample.cpu_percent, 25);
        assert_eq!(sample.memory_used_bytes, 25);
    }

    fn members(n: usize) -> Vec<Member> {
        (0..n)
            .map(|i| {
                (
                    format!("pen-{i:03}"),
                    format!("m{i:03}"),
                    format!("Worker {i:03}"),
                )
            })
            .collect()
    }

    /// m090..m099 run or wait on work, m050 was never seen, m000..m039 are idle but the placement ranker skips them
    /// (offline, drained, critical pressure, no such provider), the rest are idle and eligible, ranked by number.
    fn known(device: &str) -> Option<KnownMember> {
        let n: usize = device[1..].parse().unwrap();
        match n {
            50 => None,
            90.. => Some(KnownMember {
                load: 3,
                placement_rank: Some(n),
            }),
            0..40 => Some(KnownMember {
                load: 0,
                placement_rank: None,
            }),
            _ => Some(KnownMember {
                load: 0,
                placement_rank: Some(n),
            }),
        }
    }

    fn devices(list: &[Member]) -> Vec<String> {
        list.iter().map(|m| m.1.clone()).collect()
    }

    /// Fleet of 100 (owner 2026-12-05, docs/lanes/goat2_fleet_scale_100.md H10): the fan-out queried the first 32 by
    /// node-id order and dropped the other 68. Now the busy machines are queried first (for placement, the ones the
    /// placement ranker finds eligible on their last known status, in its order), and every other member is listed.
    #[test]
    fn a_fleet_of_100_queries_busy_machines_first_and_lists_the_rest() {
        let (queried, listed) = fanout_plan(members(100), known, false, MAX_FANOUT_REMOTES);
        assert_eq!(queried.len(), 32);
        assert_eq!(listed.len(), 68);
        let q = devices(&queried);
        for i in 90..100 {
            assert!(
                q.contains(&format!("m{i:03}")),
                "busy m{i:03} queried: {q:?}"
            );
        }

        let (queried, listed) = fanout_plan(members(100), known, true, MAX_FANOUT_REMOTES);
        let q = devices(&queried);
        assert_eq!(
            q.first().map(String::as_str),
            Some("m040"),
            "ranker order: {q:?}"
        );
        assert!(
            q.iter()
                .all(|d| known(d).and_then(|k| k.placement_rank).is_some()),
            "placement asks machines the ranker would pick, never the 40 it skips: {q:?}"
        );
        assert_eq!(listed.len(), 68);
        assert!(devices(&listed).contains(&"m000".to_owned()));
    }

    /// Review r2: 32 idle machines the ranker skips (critical pressure) must not take every live slot from a healthy
    /// machine with some load.
    #[test]
    fn placement_never_fills_the_live_slots_with_machines_the_ranker_skips() {
        let known = |device: &str| {
            let n: usize = device[1..].parse().unwrap();
            Some(if n == 99 {
                KnownMember {
                    load: 1,
                    placement_rank: Some(1),
                }
            } else {
                KnownMember {
                    load: 0,
                    placement_rank: None,
                }
            })
        };
        let (queried, _) = fanout_plan(members(100), known, true, MAX_FANOUT_REMOTES);
        assert_eq!(queried[0].1, "m099");
    }

    /// A listed (not queried) member never shows up in the placement ranking, neither eligible nor skipped.
    #[test]
    fn placement_ranks_only_queried_members() {
        let listed = listed_entry("m077", "Worker 077", None);
        let response = build_response_with_truncation(
            vec![listed],
            Some(&HostStatusPlacementArgs::default()),
            1,
        );
        let SurfaceResult::Ok { value, .. } = response else {
            panic!("host.status answers ok");
        };
        assert_eq!(value["hosts"].as_array().unwrap().len(), 1);
        assert!(
            value["placement"]["eligible"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert!(
            value["placement"]["skipped"].as_array().unwrap().is_empty(),
            "{value}"
        );
    }

    #[test]
    fn a_listed_member_names_itself_and_says_it_was_not_queried() {
        let entry = listed_entry("m077", "Worker 077", None);
        assert_eq!(entry.json["reachability"], "not_queried");
        assert_eq!(entry.json["machine"]["name"], "Worker 077");
        assert_eq!(entry.json["lastKnown"], false);
        assert!(!entry.candidate.reachable);
        let response = build_response_with_truncation(vec![entry], None, 1);
        let SurfaceResult::Ok { value, .. } = response else {
            panic!("host.status answers ok");
        };
        assert_eq!(value["hosts"][0]["host"], "m077");
        assert_eq!(value["notQueriedHosts"], 1);
        assert!(value.get("truncated").is_none());
    }
}
