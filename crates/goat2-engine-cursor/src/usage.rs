//! Cursor dashboard usage. Port of apps/engine-helper/src/engines/cursor/usageLimits.ts:23-113.
use std::time::Duration;

use goat2_contracts::{ProviderUsageSnapshot, ProviderUsageWindow, UsageWindowKind};
use goat2_engine_api::{ProbeUsageUpdate, ProviderTarget};
use serde_json::Value;

const PRODUCTION: &str = "https://api2.cursor.sh";
const MAX_BODY: usize = 1024 * 1024;

fn env<'a>(target: &'a ProviderTarget, key: &str) -> Option<&'a str> {
    target
        .launch
        .as_ref()?
        .env
        .get(key)
        .map(String::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
}

// apps/engine-helper/src/engines/cursor/backend.ts:18-45: credentials never leave a validated backend.
fn backend(value: Option<&str>) -> Option<String> {
    let parsed = reqwest::Url::parse(value.unwrap_or(PRODUCTION)).ok()?;
    let allowed = parsed.scheme() == "https"
        || (parsed.scheme() == "http"
            && matches!(
                parsed.host_str(),
                Some("localhost" | "127.0.0.1" | "[::1]" | "::1")
            ));
    if !allowed
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return None;
    }
    Some(parsed.as_str().trim_end_matches('/').to_owned())
}

fn millis(value: Option<&Value>) -> Option<i64> {
    let v = value?;
    let n = v.as_f64().or_else(|| v.as_str()?.parse::<f64>().ok())?;
    (n.is_finite() && n > 0.0 && n < i64::MAX as f64).then_some(n as i64)
}

fn map_usage(value: &Value, target: &ProviderTarget, checked_at: &str) -> ProbeUsageUpdate {
    let end = millis(value.get("billingCycleEnd"));
    let reset = end
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
    let duration = end
        .zip(millis(value.get("billingCycleStart")))
        .filter(|_| reset.is_some())
        .and_then(|(e, s)| {
            let mins = ((e as f64 - s as f64) / 60_000.0).round();
            (mins > 0.0 && mins <= u64::MAX as f64).then_some(mins as u64)
        });
    let windows: Vec<_> = [
        ("totalPercentUsed", "Overall"),
        ("autoPercentUsed", "Cursor Models"),
        ("apiPercentUsed", "Other Models"),
    ]
    .into_iter()
    .filter_map(|(id, label)| {
        let percent = value.get("planUsage")?.get(id)?.as_f64()?;
        if !percent.is_finite() {
            return None;
        }
        Some(ProviderUsageWindow {
            id: id.into(),
            kind: UsageWindowKind::Monthly,
            label: label.into(),
            model_ids: None,
            used_percent: percent.clamp(0.0, 100.0),
            resets_at: reset.clone(),
            window_duration_mins: duration,
            exhausted: None,
            observed_at: None,
        })
    })
    .collect();
    if windows.is_empty() {
        ProbeUsageUpdate::Clear
    } else {
        ProbeUsageUpdate::Snapshot(ProviderUsageSnapshot {
            provider_instance_id: target.instance_id.clone(),
            checked_at: checked_at.into(),
            windows,
            account_id: None,
            status: None,
            status_detail: None,
        })
    }
}

async fn body(mut response: reqwest::Response) -> Option<Value> {
    if response
        .content_length()
        .is_some_and(|n| n > MAX_BODY as u64)
    {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len().checked_add(chunk.len())? > MAX_BODY {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).ok()
}

#[cfg(target_os = "macos")]
async fn keychain() -> Option<String> {
    let mut cmd = tokio::process::Command::new("/usr/bin/security");
    cmd.args([
        "find-generic-password",
        "-s",
        "cursor-access-token",
        "-a",
        "cursor-user",
        "-w",
    ])
    .kill_on_drop(true);
    let out = goat2_engine_api::spawn_guard::tokio_output(&mut cmd)
        .await
        .ok()?;
    if !out.status.success() || out.stdout.len() > 65536 {
        return None;
    }
    let token = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (!token.is_empty()).then_some(token)
}
#[cfg(not(target_os = "macos"))]
async fn keychain() -> Option<String> {
    None
}

/// Probe the account dashboard; transient failures preserve the previous observation.
pub async fn read_usage_limits(
    target: &ProviderTarget,
    checked_at: &str,
    timeout: Duration,
) -> ProbeUsageUpdate {
    match tokio::time::timeout(timeout, read_inner(target, checked_at)).await {
        Ok(update) => update,
        Err(_) => ProbeUsageUpdate::Unchanged,
    }
}

async fn read_inner(target: &ProviderTarget, checked_at: &str) -> ProbeUsageUpdate {
    let Some(endpoint) = backend(env(target, "CURSOR_BACKEND_URL")) else {
        return ProbeUsageUpdate::Clear;
    };
    let client = match reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(c) => c,
        Err(_) => return ProbeUsageUpdate::Unchanged,
    };
    let token = if let Some(key) = env(target, "CURSOR_API_KEY") {
        let response = match client
            .post(format!("{endpoint}/auth/exchange_user_api_key"))
            .bearer_auth(key)
            .header("content-type", "application/json")
            .body("{}")
            .send()
            .await
        {
            Ok(r) => r,
            Err(_) => return ProbeUsageUpdate::Unchanged,
        };
        if matches!(response.status().as_u16(), 401 | 403) {
            return ProbeUsageUpdate::Clear;
        }
        if !response.status().is_success() {
            return ProbeUsageUpdate::Unchanged;
        }
        match body(response).await.and_then(|v| {
            v.get("accessToken")?
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        }) {
            Some(token) => token,
            None => return ProbeUsageUpdate::Unchanged,
        }
    } else if endpoint == PRODUCTION {
        match keychain().await {
            Some(token) => token,
            None => return ProbeUsageUpdate::Unchanged,
        }
    } else {
        return ProbeUsageUpdate::Unchanged;
    };
    // apps/engine-helper/src/engines/cursor/usageLimits.ts:229-255.
    let response = match client
        .post(format!(
            "{endpoint}/aiserver.v1.DashboardService/GetCurrentPeriodUsage"
        ))
        .bearer_auth(token)
        .header("content-type", "application/json")
        .header("connect-protocol-version", "1")
        .header("x-cursor-client-type", "cli")
        .body("{}")
        .send()
        .await
    {
        Ok(r) => r,
        Err(_) => return ProbeUsageUpdate::Unchanged,
    };
    if matches!(response.status().as_u16(), 401 | 403) {
        return ProbeUsageUpdate::Clear;
    }
    if !response.status().is_success() {
        return ProbeUsageUpdate::Unchanged;
    }
    match body(response).await {
        Some(value) => map_usage(&value, target, checked_at),
        None => ProbeUsageUpdate::Unchanged,
    }
}

#[cfg(test)]
#[path = "usage_tests.rs"]
mod tests;
