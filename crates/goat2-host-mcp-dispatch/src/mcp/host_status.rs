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
pub(crate) type Member = (String, String, String);

/// Orders fan-out members by their last known work (most first, then device id) so a capped fan-out (the
/// environment.usage fleet rollup) asks the machines doing work instead of the first ones by node-id order.
pub(crate) fn order_members_by_work(
    members: &mut [Member],
    known: impl Fn(&str) -> Option<PeerHostStatus>,
) {
    members.sort_by_cached_key(|m| {
        (
            std::cmp::Reverse(member_load(known(&m.1).as_ref()).unwrap_or(0)),
            m.1.clone(),
        )
    });
}

/// Threads running, queued and waiting on a person on a member's last known status; None when it was never seen.
fn member_load(cached: Option<&PeerHostStatus>) -> Option<u32> {
    cached.map(|status| {
        let (running, waiting) = status
            .admission
            .as_ref()
            .map(|a| (a.running, a.waiting))
            .unwrap_or((status.threads.running, status.threads.queued));
        running
            .saturating_add(waiting)
            .saturating_add(status.threads.waiting)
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
            let mut local_entry =
                entry_from_peer_status(None, &local_status, None, local_drain, None);
            let local_label = host
                .fleet_machine()
                .and_then(Result::ok)
                .map(|m| m.name)
                .unwrap_or_else(|| local_status.machine.name.clone());
            super::host_status_labels::apply_host_label(&mut local_entry.json, &local_label, None);
            let entries = vec![local_entry];
            return build_response(entries, args.placement.as_ref());
        }

        let links = host.mesh_state().pen_links_expect();
        let Some(links) = links else {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "remote_hosts_unavailable",
                "Remote machines over Pen 2 are not available on this host",
                false,
            );
        };

        let (pen_node_id, device_id, peer_name) = match links.resolve_host_target_named(target) {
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

        let mut entry = match links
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
        let local_name = local_machine.as_ref().map(|m| m.name.as_str());
        let labels =
            super::host_status_labels::peer_labels_for_members(&links.bound_members(), local_name);
        super::host_status_labels::apply_peer_label(
            &mut entry.json,
            &labels,
            &device_id,
            &peer_name,
        );
        return build_response(vec![entry], args.placement.as_ref());
    }

    // Local entry (always first).
    let local_status = build_local_status(host).await;
    let local_drain = local_status
        .drain_state
        .unwrap_or_else(|| machine_drain_state(host, &local_status.machine.node_id));
    let mut local_entry = entry_from_peer_status(None, &local_status, None, local_drain, None);
    let local_label = host
        .fleet_machine()
        .and_then(Result::ok)
        .map(|m| m.name)
        .unwrap_or_else(|| local_status.machine.name.clone());
    super::host_status_labels::apply_host_label(&mut local_entry.json, &local_label, None);
    let mut entries = vec![local_entry];

    // Fan-out to bound Pen 2 mesh members unless `local: true`, with strict concurrency,
    // response-size cap, and overall wall-clock budget.
    let pen_links = if args.local != Some(true) {
        host.mesh_state().pen_links_expect()
    } else {
        None
    };
    let mut not_queried: usize = 0;
    let mut hidden_hosts: Vec<Value> = Vec::new();
    if let Some(links) = pen_links {
        // A machine this hub hides (#4438) is neither asked nor ranked; it is only named in hiddenHosts.
        let all_bound = links.bound_members();
        let labels = super::host_status_labels::peer_labels_for_members(
            &all_bound,
            Some(&local_status.machine.name),
        );
        let (hidden, members): (Vec<Member>, Vec<Member>) = all_bound
            .into_iter()
            .filter(|(_, device_id, _)| local_status.machine.node_id != *device_id)
            .partition(|(_, device_id, _)| links.machine_hidden(device_id));
        hidden_hosts = hidden
            .into_iter()
            .map(|(_, device_id, name)| json!({ "host": device_id, "name": name }))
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
        for (pen_node_id, device_id, peer_name) in members {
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
                (device_id, peer_name, res, cached, relay)
            });
        }
        let results = futures_util::future::join_all(futures).await;
        for (device_id, peer_name, res, cached, relay) in results {
            let mut entry = match res {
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
            super::host_status_labels::apply_peer_label(
                &mut entry.json,
                &labels,
                &device_id,
                &peer_name,
            );
            entries.push(entry);
        }
        // Every member past the live budget is still listed (fleet of 100: none silently dropped).
        for (_, device_id, name) in listed {
            let cached = links.cached_host_status(&device_id);
            let mut entry = listed_entry(&device_id, &name, cached.as_ref());
            super::host_status_labels::apply_peer_label(
                &mut entry.json,
                &labels,
                &device_id,
                &name,
            );
            entries.push(entry);
        }
    }

    let mut res = build_response_with_truncation(entries, args.placement.as_ref(), not_queried);
    if !hidden_hosts.is_empty()
        && let SurfaceResult::Ok { ref mut value, .. } = res
        && let Some(obj) = value.as_object_mut()
    {
        obj.insert("hiddenHosts".into(), Value::Array(hidden_hosts));
    }
    res
}

async fn build_local_status(host: &Host) -> PeerHostStatus {
    observe_local_active_runs(host);
    let machine = WsHost::this_machine(host).unwrap_or_else(|| MachineRef {
        node_id: "local".to_owned(),
        name: goat2_fleet::label::machine_label(),
    });
    let drain_state = machine_drain_state(host, &machine.node_id);
    let relay_telemetry = host
        .mesh_state()
        .with_pen_links(|links| links.map(|links| links.aggregate_relay_counters()));
    let mut updates = host.watch_pressure();
    let mut status = build_peer_host_status_with_telemetry(
        host,
        machine,
        Some(drain_state),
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
        let active_work = *host.watch_active_runs().borrow();
        status.sample =
            goat2_fleet::host_sample(&reading, hs.pressure, hs.disk, hs.admission, active_work)
                .map(|mut sample| {
                    sample.folders_not_responding = hs.folders_not_responding;
                    sample.availability =
                        goat2_fleet::availability::class(&host.options().data_dir);
                    sample
                });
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
    /// Threads waiting on a person (needs you), ranked with running and queued work.
    attention: u32,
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

/// Free disk bytes and load per core from a host status (the placement ranker's inputs).
fn headroom(status: &PeerHostStatus) -> (Option<u64>, Option<f64>) {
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
    (disk_available_bytes, load_per_core)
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
    // The state the machine reports for itself (#4438), next to drainState, which also counts this host's own
    // outbound exclusion: after an unknown drain outcome the two show whether the machine itself changed.
    if host_id.is_some()
        && let Some(reported) = status.drain_state
    {
        obj.insert("reportedDrainState".into(), json!(reported.as_str()));
    }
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
    let (disk_available_bytes, load_per_core) = headroom(status);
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
            heavy_slots: status.sample.as_ref().map_or(0, |s| s.heavy_slots),
            max_threads,
            memory_free_ratio,
            disk_available_bytes,
            platform_os: Some(status.platform.clone()),
            providers,
            relayed,
        },
        queried: true,
        attention: status.threads.waiting,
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
            heavy_slots: 0,
            max_threads: None,
            memory_free_ratio: None,
            disk_available_bytes: None,
            platform_os: None,
            providers: Vec::new(),
            relayed: false,
        },
        queried: true,
        attention: 0,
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
        // waiting keeps its meaning for existing readers (admission queue, or needs you on a host without
        // admission); needsYou is always the threads waiting on a person.
        obj.insert("waiting".into(), json!(waiting));
        obj.insert("needsYou".into(), json!(status.threads.waiting));
        obj.insert("serverVersion".into(), json!(status.server_version));
        // Last known headroom, so "which host is free" can be read for a machine that was not asked live.
        let (disk_available_bytes, load_per_core) = headroom(status);
        if let Some(bytes) = disk_available_bytes {
            obj.insert("freeGb".into(), json!((bytes as f64 / 1e8).round() / 10.0));
        }
        if let Some(load) = load_per_core {
            obj.insert("loadPerCore".into(), json!((load * 100.0).round() / 100.0));
        }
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
            heavy_slots: 0,
            max_threads: None,
            memory_free_ratio: None,
            disk_available_bytes: None,
            platform_os: None,
            providers: Vec::new(),
            relayed: false,
        },
        queried: true,
        attention: 0,
    }
}

fn metrics_json(status: &PeerHostStatus) -> Value {
    let capacity = match (&status.sample, &status.disk) {
        (Some(sample), _) => {
            let mut capacity = json!({
                "cpuPercent": sample.cpu_percent,
                "memoryUsedBytes": sample.memory_used_bytes,
                "memoryTotalBytes": sample.memory_total_bytes,
                "loadPerCore": sample.load_per_core,
                "disk": {
                    "level": sample.disk.level,
                    "availableBytes": sample.disk.available_bytes,
                    "totalBytes": sample.disk.total_bytes,
                },
            });
            // P15-9: whether the machine stays on (`always_on`) or sleeps, for long work; absent from older hosts.
            if let Some(availability) = &sample.availability {
                capacity["availability"] = json!(availability);
            }
            capacity
        }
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
    mut entries: Vec<EvaluatedEntry>,
    placement: Option<&HostStatusPlacementArgs>,
    not_queried: usize,
) -> SurfaceResult {
    let placement_json = placement.map(|reqs| {
        let queried: Vec<&EvaluatedEntry> = entries.iter().filter(|e| e.queried).collect();
        rank_placement(&queried, reqs)
    });
    let placement_ranks: std::collections::HashMap<String, u64> = placement_json
        .as_ref()
        .and_then(|p| p["eligible"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|e| Some((e["host"].as_str()?.to_owned(), e["rank"].as_u64()?)))
        .collect();
    rank_entries(&mut entries, placement.is_some(), &placement_ranks);
    let hosts_json: Vec<Value> = entries.iter().map(|e| e.json.clone()).collect();
    let mut out = serde_json::Map::new();
    out.insert("hosts".into(), Value::Array(hosts_json));
    if not_queried > 0 {
        // Listed in hosts with reachability "not_queried" (fleet of 100: no member is dropped).
        out.insert("notQueriedHosts".into(), json!(not_queried));
    }
    if let Some(placement_json) = placement_json {
        out.insert("placement".into(), placement_json);
    }
    SurfaceResult::ok(Value::Object(out))
}

/// Threads running, queued or waiting on a person: live counts for a queried entry, the last known running and
/// waiting for a listed one.
fn entry_work(entry: &EvaluatedEntry) -> u64 {
    if entry.queried {
        u64::from(entry.candidate.running)
            + u64::from(entry.candidate.pending)
            + u64::from(entry.attention)
    } else {
        ["running", "waiting", "needsYou"]
            .iter()
            .filter_map(|k| entry.json.get(*k).and_then(Value::as_u64))
            .sum()
    }
}

/// Orders the answer so the machines an agent needs come first, and the MCP-edge byte budget
/// (goat2_host_ports::mcp::host_status_budget) keeps the most detail for them: the local host first; then, with
/// placement, the eligible hosts in the ranker's order (its recommendation first), without it the live hosts with
/// work (most first) and then the idle live hosts by headroom (lowest load per core, then most free disk); then the
/// other live hosts by work; then unsupported or unreachable ones; then members listed from their last known status
/// (most work first). Ties go by host id, so the order never depends on the order answers arrived in.
fn rank_entries(
    entries: &mut [EvaluatedEntry],
    placement: bool,
    placement_ranks: &std::collections::HashMap<String, u64>,
) {
    let skip = usize::from(
        entries
            .first()
            .is_some_and(|e| e.candidate.host_key.is_none()),
    );
    let group = |e: &EvaluatedEntry| -> (u8, u64) {
        let rank = e
            .candidate
            .host_key
            .as_ref()
            .and_then(|k| placement_ranks.get(k).copied());
        match (e.queried, e.candidate.reachable) {
            (true, true) if placement => match rank {
                Some(rank) => (0, rank),
                None => (1, u64::MAX - entry_work(e)),
            },
            (true, true) if entry_work(e) > 0 => (0, u64::MAX - entry_work(e)),
            (true, true) => (1, 0),
            (true, false) => (2, 0),
            (false, _) => (3, u64::MAX - entry_work(e)),
        }
    };
    let idle_headroom = |a: &EvaluatedEntry, b: &EvaluatedEntry| {
        let load = |e: &EvaluatedEntry| e.candidate.load_per_core.unwrap_or(f64::INFINITY);
        let disk = |e: &EvaluatedEntry| e.candidate.disk_available_bytes.unwrap_or(0);
        load(a)
            .total_cmp(&load(b))
            .then_with(|| disk(b).cmp(&disk(a)))
    };
    entries[skip..].sort_by(|a, b| {
        let (ga, gb) = (group(a), group(b));
        ga.cmp(&gb)
            .then_with(|| {
                if !placement && ga.0 == 1 {
                    idle_headroom(a, b)
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .then_with(|| a.candidate.host_key.cmp(&b.candidate.host_key))
    });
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
    let out = ranking.to_json();
    Value::Object(out)
}

#[cfg(test)]
#[path = "host_status_tests.rs"]
mod tests;
