//! The rows of scheduler.status for one machine, from its status (moved from goat2-host-core, host free).

use goat2_contracts::{HostPressureLevel, ProviderUsageStatus, ProviderUsageWindow};
use goat2_host_peer::peer::PeerHostStatus;
use serde_json::{Value, json};

use super::schedule::MAX_PROVIDERS_PER_HOST;

pub fn quota_entry_from_windows(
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

pub fn host_entry_from_remote(host_id: &str, status: &PeerHostStatus) -> Value {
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

pub fn unreachable_host_entry(
    host_id: &str,
    cached: Option<&PeerHostStatus>,
    message: &str,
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
