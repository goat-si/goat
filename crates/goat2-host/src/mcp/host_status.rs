//! `host.status` (`goat_host_status`) MCP handler: live local metrics/capacity/placement and
//! remote Pen 2 host status RPC (Bridge #1).

use std::cmp::Ordering;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{HostPressureLevel, MachineRef, ServerProviderState};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use crate::api::{ErrorCode, HostStatusArgs, HostStatusPlacementArgs, SurfaceResult, WsHost};
use crate::core::Host;
use crate::pen_links::PeerStatusError;
use crate::ws::peer::{MESH_MIN_PROTOCOL, MESH_PROTOCOL, PeerHostStatus, build_peer_host_status};

/// Maximum concurrent Pen 2 peer RPCs during a `host.status` fan-out.
const MAX_FANOUT_CONCURRENCY: usize = 8;

/// Maximum remote peers included in a single fan-out response to keep context compact.
const MAX_FANOUT_REMOTES: usize = 32;

/// Overall fan-out wall-clock budget so dead/slow peers never stall callers.
const FANOUT_TOTAL_BUDGET: Duration = Duration::from_secs(5);

/// Cap providers serialized per host entry to keep responses compact.
const MAX_PROVIDERS_PER_HOST: usize = 16;

/// Execute `host.status` for local, single remote (`host`), or mesh fan-out, with optional placement ranking.
pub(crate) async fn execute(host: &Host, args: HostStatusArgs) -> SurfaceResult {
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
            let entries = vec![entry_from_peer_status(None, &local_status, None)];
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
                entry_from_peer_status(Some(&device_id), &remote_status, Some(compat))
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
    let mut entries = vec![entry_from_peer_status(None, &local_status, None)];

    // Fan-out to bound Pen 2 mesh members unless `local: true`, with strict concurrency,
    // response-size cap, and overall wall-clock budget.
    let pen_links = if args.local != Some(true) {
        host.inner.pen_links.lock().expect("pen links").clone()
    } else {
        None
    };
    let mut omitted_hosts: usize = 0;
    if let Some(links) = pen_links {
        let mut members: Vec<(String, String, String)> = links
            .bound_members()
            .into_iter()
            .filter(|(_, device_id, _)| local_status.machine.node_id != *device_id)
            .collect();
        if members.len() > MAX_FANOUT_REMOTES {
            omitted_hosts = members.len() - MAX_FANOUT_REMOTES;
            members.truncate(MAX_FANOUT_REMOTES);
        }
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
                (device_id, res, cached)
            });
        }
        let results = futures_util::future::join_all(futures).await;
        for (device_id, res, cached) in results {
            let entry = match res {
                Ok(remote_status) => {
                    let compat = compatibility_for(&remote_status);
                    entry_from_peer_status(Some(&device_id), &remote_status, Some(compat))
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
    }

    build_response_with_truncation(entries, args.placement.as_ref(), omitted_hosts)
}

async fn build_local_status(host: &Host) -> PeerHostStatus {
    let machine = WsHost::this_machine(host).unwrap_or_else(|| MachineRef {
        node_id: "local".to_owned(),
        name: goat2_fleet::label::machine_label(),
    });
    let mut status = build_peer_host_status(host, machine);
    // Ensure local capacity metrics are populated even before the background pressure sampler's first tick.
    if status.sample.is_none()
        && let Some(hs) = WsHost::host_status(host)
    {
        let data_dir = host.inner.opts.data_dir.clone();
        if let Ok(reading) =
            tokio::task::spawn_blocking(move || goat2_fleet::probe::read(&data_dir)).await
        {
            status.sample = goat2_fleet::host_sample(&reading, hs.pressure, hs.disk, hs.admission);
        }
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
    host_key: Option<String>,
    reachable: bool,
    compatible: bool,
    pressure_level: Option<HostPressureLevel>,
    load_per_core: Option<f64>,
    running: u32,
    memory_free_ratio: Option<f64>,
    disk_available_bytes: Option<u64>,
    platform_os: Option<String>,
    providers: Vec<(String, String, bool)>,
}

fn entry_from_peer_status(
    host_id: Option<&str>,
    status: &PeerHostStatus,
    compatibility: Option<&'static str>,
) -> EvaluatedEntry {
    let metrics = metrics_json(status);
    let mut obj = serde_json::Map::new();
    obj.insert("host".into(), host_id.map_or(Value::Null, |h| json!(h)));
    obj.insert("machine".into(), json!(status.machine));
    obj.insert("reachability".into(), json!("reachable"));
    obj.insert("serverVersion".into(), json!(status.server_version));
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
        if status.server_version != crate::server::version() {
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
        .or_else(|| status.pressure.as_ref().and_then(|p| p.load_per_core));
    let running = status
        .admission
        .as_ref()
        .map(|a| a.running)
        .unwrap_or(status.threads.running);
    let providers = status
        .providers
        .iter()
        .map(|p| {
            (
                p.instance_id.clone(),
                p.driver.clone(),
                p.enabled && p.status != ServerProviderState::Disabled,
            )
        })
        .collect();

    EvaluatedEntry {
        json: Value::Object(obj),
        host_key: host_id.map(str::to_owned),
        reachable: true,
        compatible: compatibility != Some("incompatible"),
        pressure_level: status.pressure.as_ref().map(|p| p.level.clone()),
        load_per_core,
        running,
        memory_free_ratio,
        disk_available_bytes,
        platform_os: Some(status.platform.clone()),
        providers,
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
        host_key: Some(host_id.to_owned()),
        reachable: false,
        compatible: false,
        pressure_level: None,
        load_per_core: None,
        running: 0,
        memory_free_ratio: None,
        disk_available_bytes: None,
        platform_os: None,
        providers: Vec::new(),
    }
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
        obj.insert("metrics".into(), metrics_json(status));
    }
    EvaluatedEntry {
        json: Value::Object(obj),
        host_key: Some(host_id.to_owned()),
        reachable: false,
        compatible: false,
        pressure_level: None,
        load_per_core: None,
        running: 0,
        memory_free_ratio: None,
        disk_available_bytes: None,
        platform_os: None,
        providers: Vec::new(),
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
    omitted_hosts: usize,
) -> SurfaceResult {
    let hosts_json: Vec<Value> = entries.iter().map(|e| e.json.clone()).collect();
    let mut out = serde_json::Map::new();
    out.insert("hosts".into(), Value::Array(hosts_json));
    if omitted_hosts > 0 {
        out.insert("truncated".into(), json!(true));
        out.insert("omittedHosts".into(), json!(omitted_hosts));
    }
    if let Some(reqs) = placement {
        out.insert("placement".into(), rank_placement(&entries, reqs));
    }
    SurfaceResult::ok(Value::Object(out))
}

fn platform_matches(actual: &str, wanted: &str) -> bool {
    let norm = |s: &str| match s.trim().to_ascii_lowercase().as_str() {
        "darwin" | "mac" | "osx" => "macos".to_owned(),
        "win32" | "win" => "windows".to_owned(),
        other => other.to_owned(),
    };
    norm(actual) == norm(wanted)
}

fn rank_placement(entries: &[EvaluatedEntry], reqs: &HostStatusPlacementArgs) -> Value {
    struct Ranked<'a> {
        entry: &'a EvaluatedEntry,
        pressure_rank: u8,
        load: f64,
    }
    let mut eligible: Vec<Ranked<'_>> = Vec::new();
    let mut skipped: Vec<Value> = Vec::new();

    for entry in entries {
        let mut reasons: Vec<&'static str> = Vec::new();
        if !entry.reachable {
            reasons.push("unreachable");
        }
        if !entry.compatible {
            reasons.push("incompatible");
        }
        if matches!(entry.pressure_level, Some(HostPressureLevel::Critical)) {
            reasons.push("critical_pressure");
        }
        if let Some(want_os) = reqs.platform.as_deref().filter(|s| !s.trim().is_empty())
            && !entry
                .platform_os
                .as_deref()
                .is_some_and(|os| platform_matches(os, want_os))
        {
            reasons.push("platform_mismatch");
        }
        if let Some(want_id) = reqs
            .provider_instance_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            && !entry
                .providers
                .iter()
                .any(|(id, _, active)| *active && id == want_id)
        {
            reasons.push("missing_provider_instance");
        }
        if let Some(want_driver) = reqs.driver.as_deref().filter(|s| !s.trim().is_empty())
            && !entry
                .providers
                .iter()
                .any(|(_, driver, active)| *active && driver.eq_ignore_ascii_case(want_driver))
        {
            reasons.push("missing_driver");
        }

        if reasons.is_empty() {
            let pressure_rank = match entry.pressure_level {
                Some(HostPressureLevel::Ok) | None => 0,
                Some(HostPressureLevel::Elevated) => 1,
                Some(HostPressureLevel::Critical) => 2,
                Some(HostPressureLevel::Unknown(_)) => 1,
            };
            eligible.push(Ranked {
                entry,
                pressure_rank,
                load: entry.load_per_core.unwrap_or(0.5),
            });
        } else {
            skipped.push(json!({
                "host": entry.host_key,
                "reasons": reasons,
            }));
        }
    }

    eligible.sort_by(|a, b| {
        a.pressure_rank
            .cmp(&b.pressure_rank)
            .then_with(|| a.load.partial_cmp(&b.load).unwrap_or(Ordering::Equal))
            .then_with(|| a.entry.running.cmp(&b.entry.running))
            .then_with(|| {
                b.entry
                    .memory_free_ratio
                    .unwrap_or(0.0)
                    .partial_cmp(&a.entry.memory_free_ratio.unwrap_or(0.0))
                    .unwrap_or(Ordering::Equal)
            })
            .then_with(|| {
                b.entry
                    .disk_available_bytes
                    .cmp(&a.entry.disk_available_bytes)
            })
            .then_with(|| a.entry.host_key.cmp(&b.entry.host_key))
    });

    let ranked_json: Vec<Value> = eligible
        .iter()
        .enumerate()
        .map(|(idx, r)| {
            json!({
                "rank": idx + 1,
                "host": r.entry.host_key,
                "pressure": r.entry.pressure_level,
                "loadPerCore": r.entry.load_per_core,
                "running": r.entry.running,
            })
        })
        .collect();

    let recommended = eligible
        .first()
        .map(|r| r.entry.host_key.clone().map_or(Value::Null, |h| json!(h)));

    let mut out = serde_json::Map::new();
    if let Some(rec) = recommended {
        out.insert("recommended".into(), rec);
    }
    out.insert("eligible".into(), Value::Array(ranked_json));
    out.insert("skipped".into(), Value::Array(skipped));
    Value::Object(out)
}
