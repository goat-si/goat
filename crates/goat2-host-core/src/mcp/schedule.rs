//! Core MCP `schedule.*` and `scheduler.status` argument types, pre-reservation
//! validation helpers, and live `scheduler.status` execution.

use std::sync::Arc;

use goat2_contracts::{
    HostPressureLevel, MachineRef, ProviderUsageStatus, ProviderUsageWindow, ServerProviderState,
};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use crate::api::{SurfaceResult, WsHost};
use crate::core::Host;
use crate::pen_links::PeerStatusError;
use crate::ws::peer::{PeerHostStatus, build_peer_host_status};

// The argument types, limits and validators live in goat2-host-ports (PART_HOT Wave 2 W2-ports): McpHost,
// the router and the CLI name them. This path keeps resolving them.
pub use goat2_host_ports::mcp::schedule::*;

// ---------------------------------------------------------------- scheduler.status

fn quota_entry_from_windows(
    instance_id: &str,
    windows: &[ProviderUsageWindow],
    checked_at: &str,
    status: Option<&ProviderUsageStatus>,
) -> Option<Value> {
    if windows.is_empty() {
        return None;
    }
    let busiest = windows
        .iter()
        .max_by(|a, b| a.used_percent.total_cmp(&b.used_percent))?;
    let window_exhausted = |w: &ProviderUsageWindow| w.exhausted.unwrap_or(w.used_percent >= 100.0);
    let exhausted = windows.iter().any(window_exhausted);
    let resets_at = windows
        .iter()
        .filter(|w| window_exhausted(w))
        .filter_map(|w| w.resets_at.as_deref())
        .min()
        .or(busiest.resets_at.as_deref());
    let stale = matches!(
        status,
        Some(ProviderUsageStatus::Stale | ProviderUsageStatus::Unavailable)
    );
    Some(json!({
        "instanceId": instance_id,
        "busiestPercent": busiest.used_percent,
        "exhausted": exhausted,
        "resetsAt": resets_at,
        "checkedAt": checked_at,
        "stale": stale,
    }))
}

fn quotas_from_peer_status(status: &PeerHostStatus) -> Vec<Value> {
    status
        .providers
        .iter()
        .take(MAX_PROVIDERS_PER_HOST)
        .filter_map(|p| {
            let usage = p.usage.as_ref()?;
            quota_entry_from_windows(
                &p.instance_id,
                &usage.windows,
                &usage.checked_at,
                usage.status.as_ref(),
            )
        })
        .collect()
}

fn local_quotas(host: &Host, status: &PeerHostStatus) -> Vec<Value> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for p in status.providers.iter().take(MAX_PROVIDERS_PER_HOST) {
        seen.insert(p.instance_id.as_str());
        let entry = if let Some(snapshot) = host.provider_usage(&p.instance_id) {
            quota_entry_from_windows(
                &p.instance_id,
                &snapshot.windows,
                &snapshot.checked_at,
                snapshot.status.as_ref(),
            )
        } else if let Some(usage) = p.usage.as_ref() {
            quota_entry_from_windows(
                &p.instance_id,
                &usage.windows,
                &usage.checked_at,
                usage.status.as_ref(),
            )
        } else {
            None
        };
        if let Some(value) = entry {
            out.push(value);
        }
    }
    // Also include any live provider instance with recorded usage even before a provider probe
    // populated `status.providers`.
    if out.len() < MAX_PROVIDERS_PER_HOST {
        for instance_id in host.inner.providers.instance_ids() {
            if out.len() >= MAX_PROVIDERS_PER_HOST {
                break;
            }
            if seen.contains(instance_id.as_str()) {
                continue;
            }
            if let Some(snapshot) = host.provider_usage(&instance_id)
                && let Some(value) = quota_entry_from_windows(
                    &instance_id,
                    &snapshot.windows,
                    &snapshot.checked_at,
                    snapshot.status.as_ref(),
                )
            {
                out.push(value);
            }
        }
    }
    out
}

fn host_entry_from_remote(host_id: &str, status: &PeerHostStatus) -> Value {
    let running = status
        .admission
        .as_ref()
        .map(|a| a.running)
        .unwrap_or(status.threads.running);
    let queued = status
        .admission
        .as_ref()
        .map(|a| a.waiting)
        .unwrap_or(0)
        .max(status.threads.queued);
    let max_threads = status.admission.as_ref().and_then(|a| a.max_runs);
    let critical = matches!(
        status.pressure.as_ref().map(|p| &p.level),
        Some(HostPressureLevel::Critical)
    );
    let mut refusals = Vec::new();
    if let Some(pressure) = status.pressure.as_ref()
        && matches!(pressure.level, HostPressureLevel::Critical)
    {
        if pressure.reasons.is_empty() {
            refusals.push(json!({
                "code": "host_pressure",
                "message": "Remote host is under critical pressure",
            }));
        } else {
            for r in &pressure.reasons {
                refusals.push(json!({
                    "code": "host_pressure",
                    "message": r.message,
                }));
            }
        }
    }
    if max_threads.is_some_and(|max| running >= max) {
        refusals.push(json!({
            "code": "host_cap",
            "message": format!("Running threads ({running}) reached maxThreads"),
        }));
    }
    json!({
        "host": host_id,
        "reachability": "ok",
        "running": running,
        "queued": queued,
        "maxThreads": max_threads,
        "allowGoals": !critical,
        "quotas": quotas_from_peer_status(status),
        "refusals": refusals,
    })
}

fn unreachable_host_entry(host_id: &str, cached: Option<&PeerHostStatus>, message: &str) -> Value {
    let (running, queued, max_threads, quotas) = if let Some(status) = cached {
        let running = status
            .admission
            .as_ref()
            .map(|a| a.running)
            .unwrap_or(status.threads.running);
        let queued = status
            .admission
            .as_ref()
            .map(|a| a.waiting)
            .unwrap_or(0)
            .max(status.threads.queued);
        let max_threads = status.admission.as_ref().and_then(|a| a.max_runs);
        (
            Some(running),
            Some(queued),
            max_threads,
            quotas_from_peer_status(status),
        )
    } else {
        (None, None, None, Vec::new())
    };
    json!({
        "host": host_id,
        "reachability": "unreachable",
        "running": running,
        "queued": queued,
        "maxThreads": max_threads,
        "allowGoals": false,
        "quotas": quotas,
        "refusals": [{ "code": "placement_unavailable", "message": message }],
    })
}

fn unsupported_host_entry(host_id: &str, message: &str) -> Value {
    json!({
        "host": host_id,
        "reachability": "unsupported",
        "running": Value::Null,
        "queued": Value::Null,
        "maxThreads": Value::Null,
        "allowGoals": false,
        "quotas": [],
        "refusals": [{ "code": "placement_unavailable", "message": message }],
    })
}

/// Execute `scheduler.status` (`goat_scheduler_status`) using live local admission,
/// pressure, active/queued thread counts, provider status, and optional bounded Pen 2 fan-out.
pub(crate) async fn execute_scheduler_status(
    host: &Host,
    args: SchedulerStatusArgs,
) -> SurfaceResult {
    let admission = host.inner.sched.admission();
    let pressure = host.pressure();
    let local_machine = WsHost::this_machine(host).unwrap_or_else(|| MachineRef {
        node_id: "local".to_owned(),
        name: goat2_fleet::label::machine_label(),
    });
    let local_status = build_peer_host_status(host, local_machine);

    let local_running = u32::try_from(admission.running)
        .unwrap_or(u32::MAX)
        .max(local_status.threads.running);
    let local_queued = u32::try_from(admission.waiting)
        .unwrap_or(u32::MAX)
        .max(local_status.threads.queued);
    let local_max_threads = admission.max_runs.and_then(|n| u32::try_from(n).ok());
    let local_critical = pressure.level == crate::pressure::Level::Critical;

    let mut local_refusals = Vec::new();
    if local_critical {
        if pressure.reasons.is_empty() {
            local_refusals.push(json!({
                "code": "host_pressure",
                "message": "Local host is under critical pressure",
            }));
        } else {
            for r in &pressure.reasons {
                local_refusals.push(json!({
                    "code": "host_pressure",
                    "message": r.message,
                }));
            }
        }
    }
    if admission
        .max_runs
        .is_some_and(|max| admission.running >= max)
    {
        local_refusals.push(json!({
            "code": "host_cap",
            "message": format!("Running threads ({}) reached maxThreads", admission.running),
        }));
    }

    let mut total_running = local_running;
    let mut hosts = vec![json!({
        "host": Value::Null,
        "reachability": "ok",
        "running": local_running,
        "queued": local_queued,
        "maxThreads": local_max_threads,
        "allowGoals": !local_critical,
        "quotas": local_quotas(host, &local_status),
        "refusals": local_refusals,
    })];

    let mut cooldowns = Vec::new();
    let now_rfc3339 =
        crate::scheduled_tasks::format_rfc3339_ms(chrono::Utc::now().timestamp_millis());
    for p in local_status.providers.iter().take(MAX_PROVIDERS_PER_HOST) {
        if p.enabled && p.status == ServerProviderState::Error {
            cooldowns.push(json!({
                "instanceId": p.instance_id,
                "model": "*",
                "failure": "provider_error",
                "until": &now_rfc3339,
            }));
        }
    }

    let held_ids: Vec<String> = admission
        .held_by_pressure
        .iter()
        .map(|id| id.as_str().to_owned())
        .collect();
    let mut decisions = Vec::new();
    if !held_ids.is_empty() {
        decisions.push(json!({
            "at": &now_rfc3339,
            "owner": "local",
            "outcome": "refused",
            "host": Value::Null,
            "reason": format!(
                "Host pressure ({}) is holding {} thread(s)",
                pressure.level.as_str(),
                held_ids.len()
            ),
        }));
    }

    let pen_links = if args.local != Some(true) {
        host.inner
            .pen_links
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    } else {
        None
    };

    if let Some(links) = pen_links {
        let mut members: Vec<(String, String, String)> = links
            .bound_members()
            .into_iter()
            .filter(|(_, device_id, _)| local_status.machine.node_id != *device_id)
            .collect();
        if members.len() > MAX_FANOUT_REMOTES {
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
                            "scheduler.status fan-out budget exceeded".into(),
                        )),
                    },
                    _ => Err(PeerStatusError::Unreachable(
                        "scheduler.status fan-out budget exceeded".into(),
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
                    let remote_running = remote_status
                        .admission
                        .as_ref()
                        .map(|a| a.running)
                        .unwrap_or(remote_status.threads.running);
                    total_running = total_running.saturating_add(remote_running);
                    for p in remote_status.providers.iter().take(MAX_PROVIDERS_PER_HOST) {
                        if p.enabled && p.status == ServerProviderState::Error {
                            cooldowns.push(json!({
                                "instanceId": p.instance_id,
                                "model": "*",
                                "failure": "provider_error",
                                "until": &now_rfc3339,
                            }));
                        }
                    }
                    host_entry_from_remote(&device_id, &remote_status)
                }
                Err(PeerStatusError::VersionMismatch) => {
                    unsupported_host_entry(&device_id, "incompatible mesh protocol version")
                }
                Err(PeerStatusError::Unsupported(message)) => {
                    unsupported_host_entry(&device_id, &message)
                }
                Err(PeerStatusError::IdentityMismatch) => unreachable_host_entry(
                    &device_id,
                    None,
                    "remote machine failed Pen 2 identity verification",
                ),
                Err(PeerStatusError::Unreachable(message)) => {
                    unreachable_host_entry(&device_id, cached.as_ref(), &message)
                }
                Err(PeerStatusError::NotFound | PeerStatusError::Ambiguous) => continue,
            };
            hosts.push(entry);
        }
    }

    let controller_enabled = host.inner.scheduled_tasks.is_running() && !host.is_shutting_down();

    SurfaceResult::ok(json!({
        "controllerEnabled": controller_enabled,
        "maxRunningThreads": local_max_threads,
        "threads": total_running,
        "hosts": hosts,
        "cooldowns": cooldowns,
        "decisions": decisions,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn interval_create_deserializes_and_validates() {
        let args: ScheduleCreateArgs = serde_json::from_value(json!({
            "projectId": "proj-1",
            "title": "Hourly check",
            "prompt": "Check repository status.",
            "schedule": {
                "type": "interval",
                "everyMs": 60_000
            },
            "notificationPolicy": "failed_runs_only",
            "enabled": true,
            "bindToCurrentThread": true,
            "freshSession": false,
            "clientRequestId": "req-1"
        }))
        .expect("valid interval payload");
        assert_eq!(args.schedule.kind, ScheduleTriggerKind::Interval);
        assert_eq!(args.schedule.every_ms, Some(60_000));
        assert_eq!(
            args.notification_policy,
            Some(NotificationPolicy::FailedRunsOnly)
        );
        assert!(validate_create(&args).is_ok());
    }

    #[test]
    fn interval_rejects_below_minimum_cadence() {
        let args: ScheduleCreateArgs = serde_json::from_value(json!({
            "prompt": "Too fast",
            "schedule": {
                "type": "interval",
                "everyMs": 59_999
            }
        }))
        .expect("deserializes");
        let err = validate_create(&args).unwrap_err();
        assert!(err.contains("60000"), "{err}");
    }

    #[test]
    fn fixed_time_validates_time_of_day_and_weekdays() {
        let ok: ScheduleCreateArgs = serde_json::from_value(json!({
            "prompt": "Morning standup digest",
            "schedule": {
                "type": "fixed_time",
                "timeOfDay": "09:05",
                "weekdays": [1, 2, 3, 4, 5]
            }
        }))
        .expect("valid fixed_time");
        assert!(validate_create(&ok).is_ok());

        for bad_time in ["24:00", "09:60", "9:00", "ab:cd", "12:3"] {
            let bad: ScheduleCreateArgs = serde_json::from_value(json!({
                "prompt": "Check",
                "schedule": {
                    "type": "fixed_time",
                    "timeOfDay": bad_time
                }
            }))
            .expect("deserializes");
            assert!(
                validate_create(&bad).is_err(),
                "expected invalid timeOfDay for {bad_time}"
            );
        }

        let dup_days: ScheduleCreateArgs = serde_json::from_value(json!({
            "prompt": "Check",
            "schedule": {
                "type": "fixed_time",
                "timeOfDay": "10:00",
                "weekdays": [1, 1]
            }
        }))
        .expect("deserializes");
        assert!(
            validate_create(&dup_days)
                .unwrap_err()
                .contains("duplicate")
        );

        let out_of_range: ScheduleCreateArgs = serde_json::from_value(json!({
            "prompt": "Check",
            "schedule": {
                "type": "fixed_time",
                "timeOfDay": "10:00",
                "weekdays": [7]
            }
        }))
        .expect("deserializes");
        assert!(validate_create(&out_of_range).is_err());

        let empty_days: ScheduleCreateArgs = serde_json::from_value(json!({
            "prompt": "Check",
            "schedule": {
                "type": "fixed_time",
                "timeOfDay": "10:00",
                "weekdays": []
            }
        }))
        .expect("deserializes");
        assert!(validate_create(&empty_days).is_err());
    }

    #[test]
    fn webhook_validates_signature_dedupe_age_and_filters() {
        let ok: ScheduleCreateArgs = serde_json::from_value(json!({
            "prompt": "Handle GitHub check run",
            "schedule": {
                "type": "webhook",
                "signature": {
                    "header": "X-Hub-Signature-256",
                    "prefix": "sha256=",
                    "encoding": "hex",
                    "required": true,
                    "secretRef": "sec_123"
                },
                "maxDeliveryAgeMinutes": 30,
                "dedupe": {
                    "replayKey": "{{headers.x-github-delivery}}",
                    "coalesceKey": "{{body.check_run.id}}",
                    "coalesceWindowSeconds": 60
                },
                "filters": [
                    { "path": "body.action", "op": "equals", "value": "completed" },
                    { "path": "body.conclusion", "op": "notEquals", "value": null },
                    { "path": "body.ref", "op": "startsWith", "value": "refs/heads/" },
                    { "path": "body.status", "op": "in", "value": ["failed", "timed_out"] },
                    { "path": "body.pull_request", "op": "exists", "value": true }
                ],
                "allowChecksWithoutPullRequest": false
            }
        }))
        .expect("valid webhook");
        assert!(validate_create(&ok).is_ok());

        // Explicit nulls on optional webhook fields deserialize cleanly.
        let nullable: ScheduleCreateArgs = serde_json::from_value(json!({
            "prompt": "Minimal webhook",
            "schedule": {
                "type": "webhook",
                "signature": null,
                "maxDeliveryAgeMinutes": null,
                "dedupe": null,
                "filters": null,
                "allowChecksWithoutPullRequest": null
            }
        }))
        .expect("nullable webhook fields");
        assert!(validate_create(&nullable).is_ok());

        // Too many filters (> 16).
        let filters: Vec<Value> = (0..17)
            .map(|i| json!({ "path": format!("k{i}"), "op": "exists" }))
            .collect();
        let too_many: ScheduleCreateArgs = serde_json::from_value(json!({
            "prompt": "Too many filters",
            "schedule": {
                "type": "webhook",
                "filters": filters
            }
        }))
        .expect("deserializes");
        assert!(validate_create(&too_many).unwrap_err().contains("16"));

        // Invalid signature encoding.
        let bad_encoding: ScheduleCreateArgs = serde_json::from_value(json!({
            "prompt": "Bad sig",
            "schedule": {
                "type": "webhook",
                "signature": {
                    "header": "X-Sig",
                    "encoding": "sha1"
                }
            }
        }))
        .expect("deserializes");
        assert!(
            validate_create(&bad_encoding)
                .unwrap_err()
                .contains("encoding")
        );

        // Invalid coalesce window & maxDeliveryAgeMinutes.
        let bad_age: ScheduleCreateArgs = serde_json::from_value(json!({
            "prompt": "Bad age",
            "schedule": {
                "type": "webhook",
                "maxDeliveryAgeMinutes": 1441
            }
        }))
        .expect("deserializes");
        assert!(validate_create(&bad_age).is_err());

        let bad_coalesce: ScheduleCreateArgs = serde_json::from_value(json!({
            "prompt": "Bad dedupe",
            "schedule": {
                "type": "webhook",
                "dedupe": {
                    "coalesceWindowSeconds": 5
                }
            }
        }))
        .expect("deserializes");
        assert!(validate_create(&bad_coalesce).is_err());
    }

    #[test]
    fn rejects_blank_prompt_invalid_important_updates_and_unknown_fields() {
        let blank_prompt: ScheduleCreateArgs = serde_json::from_value(json!({
            "prompt": "   \t\n  ",
            "schedule": { "type": "interval", "everyMs": 60_000 }
        }))
        .expect("deserializes");
        assert!(
            validate_create(&blank_prompt)
                .unwrap_err()
                .contains("prompt")
        );

        let bad_policy: ScheduleCreateArgs = serde_json::from_value(json!({
            "prompt": "Monitor builds",
            "schedule": { "type": "interval", "everyMs": 60_000 },
            "notificationPolicy": "important_updates",
            "bindToCurrentThread": false
        }))
        .expect("deserializes");
        assert!(
            validate_create(&bad_policy)
                .unwrap_err()
                .contains("important_updates")
        );

        // Unknown fields must fail deserialization across argument structs.
        assert!(
            serde_json::from_value::<ScheduleCreateArgs>(json!({
                "prompt": "Check",
                "schedule": { "type": "interval", "everyMs": 60_000 },
                "unexpected": true
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<ScheduleRunArgs>(json!({
                "scheduledTaskId": "wrong-key"
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<SchedulerStatusArgs>(json!({
                "local": true,
                "extra": 1
            }))
            .is_err()
        );
    }

    #[test]
    fn update_distinguishes_omitted_vs_null_title_and_validates_other_args() {
        let omitted: ScheduleUpdateArgs = serde_json::from_value(json!({
            "scheduledTaskId": "task-1",
            "enabled": false
        }))
        .expect("omitted title");
        assert_eq!(omitted.title, None);
        assert!(validate_update(&omitted).is_ok());

        let cleared: ScheduleUpdateArgs = serde_json::from_value(json!({
            "scheduledTaskId": "task-1",
            "title": null
        }))
        .expect("null title");
        assert_eq!(cleared.title, Some(None));
        assert!(validate_update(&cleared).is_ok());

        let blank_title: ScheduleUpdateArgs = serde_json::from_value(json!({
            "scheduledTaskId": "task-1",
            "title": "   "
        }))
        .expect("blank title");
        assert!(validate_update(&blank_title).is_err());

        let run_ok: ScheduleRunArgs = serde_json::from_value(json!({
            "taskId": "task-1",
            "clientRequestId": "run-1"
        }))
        .expect("valid run");
        assert!(validate_run(&run_ok).is_ok());

        let del_bad: ScheduleDeleteArgs = serde_json::from_value(json!({
            "scheduledTaskId": "   "
        }))
        .expect("deserializes");
        assert!(validate_delete(&del_bad).is_err());

        let delivery_ok: ScheduleDeliveryListArgs = serde_json::from_value(json!({
            "scheduledTaskId": "task-1"
        }))
        .expect("deserializes");
        assert!(validate_delivery_list(&delivery_ok).is_ok());

        let list_ok: ScheduleListArgs = serde_json::from_value(json!({})).expect("empty list args");
        assert!(validate_list(&list_ok).is_ok());
    }
}
