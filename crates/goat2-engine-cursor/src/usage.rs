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

/// The backend URL the CLI child uses: the instance environment's, else the host's (which the child
/// inherits), else none (production).
fn effective_backend<'a>(target: &'a ProviderTarget, host: Option<&'a str>) -> Option<&'a str> {
    env(target, "CURSOR_BACKEND_URL")
        .or_else(|| host.map(str::trim).filter(|value| !value.is_empty()))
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
            credits: None,
            reset_credits: None,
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

/// Probe the account dashboard; transient failures preserve the previous observation.
pub async fn read_usage_limits(
    target: &ProviderTarget,
    checked_at: &str,
    timeout: Duration,
) -> ProbeUsageUpdate {
    read_usage_limits_with(target, None, checked_at, timeout).await
}

/// [read_usage_limits] that may also use GOAT's stored browser sign-in under `data_dir`
/// (crate::stored_sign_in), as the engine helper did (usageLimits.ts: `CURSOR_AUTH_TOKEN`, else an
/// API key or the stored sign-in's key exchanged for an access token). Cursor's own credential
/// stores are never read (docs/design/os-side-effects.md OS-KEYCHAIN).
pub async fn read_usage_limits_with(
    target: &ProviderTarget,
    data_dir: Option<&std::path::Path>,
    checked_at: &str,
    timeout: Duration,
) -> ProbeUsageUpdate {
    match tokio::time::timeout(timeout, read_inner(target, data_dir, checked_at)).await {
        Ok(update) => update,
        Err(_) => ProbeUsageUpdate::Unchanged,
    }
}

async fn read_inner(
    target: &ProviderTarget,
    data_dir: Option<&std::path::Path>,
    checked_at: &str,
) -> ProbeUsageUpdate {
    // The backend the child process talks to: the instance's, else the host's it inherits. A key is
    // only ever sent there (an instance key must not reach production when the host points the CLI
    // at another backend).
    let host_backend = std::env::var("CURSOR_BACKEND_URL").ok();
    let Some(endpoint) = backend(effective_backend(target, host_backend.as_deref())) else {
        return ProbeUsageUpdate::Clear;
    };
    let client = match reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(c) => c,
        Err(_) => return ProbeUsageUpdate::Unchanged,
    };
    let scope = crate::stored_sign_in::Scope::from_env(target, data_dir);
    let key = scope
        .api_key
        .clone()
        .or_else(|| scope.stored.as_ref().map(|stored| stored.api_key.clone()));
    let token = if let Some(token) = scope.auth_token.clone() {
        token
    } else if let Some(key) = key {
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
    } else {
        // Only credentials GOAT holds are used; a CLI login's token store is another app's.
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
