//! Local OpenCode Go usage limits. Never expose credentials or response bodies.
use crate::{
    common::usage_limits::{MAX_USAGE_BODY_BYTES, clamp_percent, unavailable_usage_snapshot},
    seam::UsageReport,
};
use goat2_engine_api::LaunchSpec;
use serde_json::Value;
use std::{collections::HashSet, path::PathBuf, time::Duration};

/// A launch variable, else the host's own: what the OpenCode child will see.
pub(super) fn variable(launch: Option<&LaunchSpec>, key: &str) -> Option<String> {
    launch
        .and_then(|s| s.env.get(key))
        .cloned()
        .or_else(|| std::env::var(key).ok())
}

/// Port of `apps/engine-helper/src/engines/opencode/usageLimits.ts:33-226`.
pub(crate) async fn read(
    instance: &str,
    checked_at: &str,
    launch: Option<&LaunchSpec>,
) -> UsageReport {
    read_at(
        instance,
        checked_at,
        launch,
        "https://opencode.ai/zen/go/v1/usage",
    )
    .await
}

async fn read_at(
    instance: &str,
    checked_at: &str,
    launch: Option<&LaunchSpec>,
    usage_url: &str,
) -> UsageReport {
    let unavailable = || {
        UsageReport::Snapshot(unavailable_usage_snapshot(
            instance.to_owned().into(),
            checked_at.into(),
        ))
    };
    if variable(launch, "OPENCODE_SERVER_URL").is_some_and(|v| !v.trim().is_empty()) {
        return UsageReport::Clear;
    }
    let task = async {
        let data_home = variable(launch, "XDG_DATA_HOME")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                variable(launch, "HOME")
                    .or_else(|| variable(launch, "USERPROFILE"))
                    .map(|s| PathBuf::from(s).join(".local/share"))
            })
            .ok_or(())?;
        let auth_content = variable(launch, "OPENCODE_AUTH_CONTENT").filter(|s| !s.is_empty());
        let contents = match auth_content.as_ref() {
            Some(value) => value.clone(),
            None => match tokio::fs::read_to_string(data_home.join("opencode/auth.json")).await {
                Ok(value) => value,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => "{}".into(),
                Err(_) => return Err(()),
            },
        };
        let auth: Value = serde_json::from_str(&contents).map_err(|_| ())?;
        if !auth.is_object() {
            return Err(());
        }
        let api = auth
            .get("opencode-go")
            .filter(|v| v.get("type").and_then(Value::as_str) == Some("api"))
            .and_then(|v| v.get("key"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| variable(launch, "OPENCODE_API_KEY"));
        let database = variable(launch, "OPENCODE_DB").unwrap_or_else(|| "opencode.db".into());
        let mut keys = Vec::new();
        if auth_content.is_none() && database != ":memory:" {
            let path = data_home.join("opencode").join(database);
            for id in ["opencode", "opencode-go"] {
                if let Some(key) = stored_key(&path, id) {
                    keys.push(key);
                }
            }
        }
        if let Some(key) = api {
            keys.push(key);
        }
        let mut seen = HashSet::new();
        let keys: Vec<_> = keys
            .into_iter()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty() && seen.insert(v.clone()))
            .collect();
        if keys.is_empty() {
            return Ok(UsageReport::Clear);
        }
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| ())?;
        for (index, key) in keys.iter().enumerate() {
            let mut response = client
                .get(usage_url)
                .bearer_auth(key)
                .send()
                .await
                .map_err(|_| ())?;
            if matches!(response.status().as_u16(), 401 | 403) && index + 1 < keys.len() {
                continue;
            }
            if response.status().as_u16() == 403 {
                return Ok(UsageReport::Clear);
            }
            if !response.status().is_success() {
                return Err(());
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| ())? {
                if bytes.len() + chunk.len() > MAX_USAGE_BODY_BYTES {
                    return Err(());
                }
                bytes.extend_from_slice(&chunk);
            }
            let value: Value = serde_json::from_slice(&bytes).map_err(|_| ())?;
            return parse_usage(instance, checked_at, &value)
                .map(UsageReport::Snapshot)
                .ok_or(());
        }
        Err(())
    };
    match tokio::time::timeout(Duration::from_secs(5), task).await {
        Ok(Ok(result)) => result,
        _ => unavailable(),
    }
}

fn stored_key(path: &std::path::Path, id: &str) -> Option<String> {
    let db =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .ok()?;
    db.busy_timeout(Duration::from_millis(100)).ok()?;
    let raw: String = db.query_row("SELECT value FROM credential WHERE integration_id = ?1 AND active IS NOT 0 ORDER BY active DESC, time_created DESC, id DESC LIMIT 1", [id], |row| row.get(0)).ok()?;
    let value: Value = serde_json::from_str(&raw).ok()?;
    if value.get("type")?.as_str()? != "key" {
        return None;
    }
    if let Some(server) = value.pointer("/metadata/server").and_then(Value::as_str) {
        let url = url::Url::parse(server).ok()?;
        if format!(
            "{}{}",
            url.origin().ascii_serialization(),
            url.path().trim_end_matches('/')
        ) != "https://opencode.ai/console"
        {
            return None;
        }
    }
    value.get("key")?.as_str().map(str::to_owned)
}

fn parse_usage(
    instance: &str,
    checked_at: &str,
    value: &Value,
) -> Option<goat2_contracts::ProviderUsageSnapshot> {
    let mut windows = Vec::new();
    for (name, id, kind, label, duration) in [
        ("rolling", "go_rolling", "session", "Go · Session", 300),
        ("weekly", "go_weekly", "weekly", "Go · Weekly", 10080),
        ("monthly", "go_monthly", "monthly", "Go · Monthly", 43200),
    ] {
        let window = value.get("usage")?.get(name)?;
        let percent = window.get("percent")?.as_f64()?;
        if !percent.is_finite() {
            return None;
        }
        let reset = chrono::DateTime::parse_from_rfc3339(window.get("resetsAt")?.as_str()?)
            .ok()?
            .with_timezone(&chrono::Utc)
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        windows.push(serde_json::json!({"id":id,"kind":kind,"label":label,"windowDurationMins":duration,"usedPercent":clamp_percent(percent),"resetsAt":reset}));
    }
    serde_json::from_value(
        serde_json::json!({"providerInstanceId":instance,"checkedAt":checked_at,"windows":windows}),
    )
    .ok()
}

#[cfg(test)]
#[path = "usage_limits_tests.rs"]
mod tests;
