//! The rows of scheduler.status for one machine, from its status (moved from goat2-host-core, host free).

use goat2_contracts::{HostPressureLevel, ProviderUsageStatus, ProviderUsageWindow};
use goat2_host_engines::providers::mcp_usage::{
    partition_usage_secrets, project_usage_windows, sanitize_usage_text_with,
};
use goat2_host_peer::peer::PeerHostStatus;
use serde_json::{Map, Value, json};

use super::schedule::MAX_PROVIDERS_PER_HOST;
use crate::api::SurfaceResult;

pub fn quota_entry_from_windows(
    instance_id: &str,
    windows: &[ProviderUsageWindow],
    checked_at: &str,
    status: Option<&ProviderUsageStatus>,
    redaction_values: &[String],
) -> Option<Value> {
    if windows.is_empty() {
        return None;
    }
    let busiest = windows
        .iter()
        .max_by(|a, b| a.used_percent.total_cmp(&b.used_percent))?;
    let window_exhausted = |w: &ProviderUsageWindow| w.exhausted.unwrap_or(w.used_percent >= 100.0);
    let exhausted = windows.iter().any(window_exhausted);
    let (secrets, short) = partition_usage_secrets(redaction_values);
    let resets_at = windows
        .iter()
        .filter(|w| window_exhausted(w))
        .filter_map(|w| w.resets_at.as_deref())
        .min()
        .or(busiest.resets_at.as_deref())
        .map(|s| sanitize_usage_text_with(s, &secrets, &short));
    let stale = matches!(
        status,
        Some(ProviderUsageStatus::Stale | ProviderUsageStatus::Unavailable)
    );
    let (projected, windows_omitted) = project_usage_windows(windows, &secrets, &short);
    let mut out = Map::new();
    out.insert("instanceId".into(), json!(instance_id));
    out.insert("busiestPercent".into(), json!(busiest.used_percent));
    out.insert("exhausted".into(), json!(exhausted));
    out.insert("resetsAt".into(), json!(resets_at));
    out.insert(
        "checkedAt".into(),
        json!(sanitize_usage_text_with(checked_at, &secrets, &short)),
    );
    out.insert("stale".into(), json!(stale));
    out.insert("windows".into(), Value::Array(projected));
    if windows_omitted > 0 {
        out.insert("windowsOmitted".into(), json!(windows_omitted));
    }
    Some(Value::Object(out))
}

/// Fit a `scheduler.status` result under `max_bytes` by stripping per-window arrays from remote
/// hosts first, then the local host, leaving `windowsOmitted` counts while keeping all summary keys.
/// If still over `max_bytes`, drops `windowsOmitted` markers as a final pass.
pub fn compact_scheduler_status(result: &mut SurfaceResult, max_bytes: usize) {
    if serde_json::to_vec(&*result).is_ok_and(|bytes| bytes.len() <= max_bytes) {
        return;
    }
    let host_count = match result {
        SurfaceResult::Ok { value, .. } => value
            .get("hosts")
            .and_then(Value::as_array)
            .map_or(0, Vec::len),
        _ => return,
    };
    for idx in (0..host_count).rev() {
        let mut stripped_any = false;
        if let SurfaceResult::Ok { value, .. } = result
            && let Some(quotas) = value
                .get_mut("hosts")
                .and_then(Value::as_array_mut)
                .and_then(|hosts| hosts.get_mut(idx))
                .and_then(|host| host.get_mut("quotas"))
                .and_then(Value::as_array_mut)
        {
            for quota in quotas {
                let Some(obj) = quota.as_object_mut() else {
                    continue;
                };
                if let Some(windows) = obj.remove("windows").and_then(|v| match v {
                    Value::Array(items) => Some(items),
                    _ => None,
                }) {
                    let prev = obj
                        .get("windowsOmitted")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    let omitted = prev.saturating_add(windows.len() as u64);
                    if omitted > 0 {
                        obj.insert("windowsOmitted".into(), json!(omitted));
                    }
                    stripped_any = true;
                }
            }
        }
        if stripped_any && serde_json::to_vec(&*result).is_ok_and(|bytes| bytes.len() <= max_bytes)
        {
            return;
        }
    }
    for idx in (0..host_count).rev() {
        let mut trimmed_any = false;
        if let SurfaceResult::Ok { value, .. } = result
            && let Some(quotas) = value
                .get_mut("hosts")
                .and_then(Value::as_array_mut)
                .and_then(|hosts| hosts.get_mut(idx))
                .and_then(|host| host.get_mut("quotas"))
                .and_then(Value::as_array_mut)
        {
            for quota in quotas {
                if let Some(obj) = quota.as_object_mut()
                    && obj.remove("windowsOmitted").is_some()
                {
                    trimmed_any = true;
                }
            }
        }
        if trimmed_any && serde_json::to_vec(&*result).is_ok_and(|bytes| bytes.len() <= max_bytes) {
            return;
        }
    }
}

fn quotas_from_peer_status(status: &PeerHostStatus, redaction_values: &[String]) -> Vec<Value> {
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
                redaction_values,
            )
        })
        .collect()
}

pub fn host_entry_from_remote(
    host_id: &str,
    status: &PeerHostStatus,
    redaction_values: &[String],
) -> Value {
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
        "quotas": quotas_from_peer_status(status, redaction_values),
        "refusals": refusals,
    })
}

pub fn unreachable_host_entry(
    host_id: &str,
    cached: Option<&PeerHostStatus>,
    message: &str,
    redaction_values: &[String],
) -> Value {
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
            quotas_from_peer_status(status, redaction_values),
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

pub fn unsupported_host_entry(host_id: &str, message: &str) -> Value {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::outbound::ANTIGRAVITY_MCP_RESULT_MAX_BYTES;
    use goat2_contracts::UsageWindowKind;

    fn fleet_status(host_count: usize) -> SurfaceResult {
        let quotas: Vec<Value> = ["codex", "claudeAgent", "antigravity"]
            .iter()
            .map(|id| {
                let ws: Vec<ProviderUsageWindow> = (0..4)
                    .map(|i| ProviderUsageWindow {
                        id: format!("{id}-w{i}"),
                        kind: UsageWindowKind::Session,
                        label: format!("{id} Window {i}"),
                        model_ids: None,
                        used_percent: 25.0 * i as f64,
                        resets_at: Some("2026-12-01T17:00:00Z".into()),
                        window_duration_mins: None,
                        exhausted: None,
                        observed_at: None,
                    })
                    .collect();
                quota_entry_from_windows(id, &ws, "2026-12-01T12:00:00Z", None, &[]).unwrap()
            })
            .collect();
        let hosts: Vec<Value> = (0..host_count)
            .map(|i| {
                json!({
                    "host": if i == 0 { Value::Null } else { json!(format!("cc-{i:02}")) },
                    "reachability": "ok", "running": 1, "queued": 0, "maxThreads": 8,
                    "allowGoals": true, "quotas": quotas, "refusals": [],
                })
            })
            .collect();
        SurfaceResult::ok(json!({
            "controllerEnabled": true, "maxRunningThreads": 8, "threads": host_count,
            "hosts": hosts, "cooldowns": [], "decisions": [],
        }))
    }

    #[test]
    fn compacts_fleet_scheduler_status_under_antigravity_cap() {
        let mut six = fleet_status(6);
        assert!(serde_json::to_vec(&six).unwrap().len() > ANTIGRAVITY_MCP_RESULT_MAX_BYTES);
        compact_scheduler_status(&mut six, ANTIGRAVITY_MCP_RESULT_MAX_BYTES);
        assert!(serde_json::to_vec(&six).unwrap().len() <= ANTIGRAVITY_MCP_RESULT_MAX_BYTES);
        let SurfaceResult::Ok { value, .. } = six else {
            panic!("expected ok");
        };
        assert!(value["hosts"][0]["quotas"][0].get("windows").is_some());
        assert!(value["hosts"][5]["quotas"][0].get("windows").is_none());
        assert_eq!(value["hosts"][5]["quotas"][0]["windowsOmitted"], 4);
        assert_eq!(value["hosts"][5]["quotas"][0]["busiestPercent"], 75.0);

        let mut thirteen = fleet_status(13);
        compact_scheduler_status(&mut thirteen, ANTIGRAVITY_MCP_RESULT_MAX_BYTES);
        assert!(serde_json::to_vec(&thirteen).unwrap().len() <= ANTIGRAVITY_MCP_RESULT_MAX_BYTES);
        let SurfaceResult::Ok { value: v13, .. } = thirteen else {
            panic!("expected ok");
        };
        assert!(
            v13["hosts"][12]["quotas"][0]
                .get("windowsOmitted")
                .is_none()
        );
        assert_eq!(v13["hosts"][12]["quotas"][0]["busiestPercent"], 75.0);
    }
}
