//! OpenCode 2 server usage limits (`GET /api/experimental/usage/limits`).
//!
//! Port of `apps/engine-helper/src/engines/opencode2/usageLimits.ts` (GOAT v1
//! `provider-opencode/src/server/v2/usageLimits.ts:1-185`): a 5-second bound, a 1 MiB body, Go
//! subscription meters and Console budgets as usage windows. Only `404`, `405` or a `200 text/html`
//! answer means "this server has no such route" ([None]: the caller may fall back to the legacy Go
//! credentials); `data: null` is authoritative ([UsageReport::Clear]); anything else malformed or
//! failed is an unavailable snapshot. Credentials and bodies never leave this module.

use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::{
    common::usage_limits::{
        MAX_USAGE_BODY_BYTES, clamp_percent, is_record, read_bounded_json,
        unavailable_usage_snapshot,
    },
    runtime::http::{Http, Request},
    seam::UsageReport,
};

use super::collate::locale_compare;

/// usageLimits.ts:12 `OPENCODE2_USAGE_TIMEOUT_MS`.
pub(super) const TIMEOUT: Duration = Duration::from_secs(5);
/// usageLimits.ts:13: the largest ECMAScript time value.
const MAX_DATE_MS: f64 = 8_640_000_000_000_000.0;

/// usageLimits.ts:15-20.
fn kind_order(kind: &str) -> u8 {
    match kind {
        "session" => 0,
        "weekly" => 1,
        "monthly" => 2,
        "other" => 3,
        _ => 99,
    }
}

struct Meter {
    percent: f64,
    limited: bool,
    resets_at: f64,
}

struct BudgetModel {
    provider_id: String,
    model_id: String,
    name: String,
    spent: Option<f64>,
}

struct Budget {
    id: String,
    limit: f64,
    spent: f64,
    combined: bool,
    per_model: bool,
    all: bool,
    models: Vec<BudgetModel>,
    shared: bool,
    resets_at: f64,
}

fn finite(value: Option<&Value>) -> Option<f64> {
    value
        .and_then(Value::as_f64)
        .filter(|number| number.is_finite())
}

/// usageLimits.ts:60-62 `isInstant`.
fn instant(value: Option<&Value>) -> Option<f64> {
    finite(value).filter(|number| number.abs() <= MAX_DATE_MS)
}

/// usageLimits.ts:64-66.
fn budget_percent(spent: f64, limit: f64) -> f64 {
    if limit <= 0.0 {
        100.0
    } else {
        clamp_percent(spent / limit * 100.0)
    }
}

/// usageLimits.ts:68-70: `new Date(ms).toISOString()` for any valid time value (years beyond
/// 0..=9999 use the six-digit signed form, as ECMAScript does).
pub(super) fn iso_time(ms: f64) -> String {
    // TimeClip: ToIntegerOrInfinity truncates towards zero.
    let ms = ms.trunc() as i64;
    let days = ms.div_euclid(86_400_000);
    let in_day = ms.rem_euclid(86_400_000);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let year = if (0..=9999).contains(&year) {
        format!("{year:04}")
    } else if year < 0 {
        format!("-{:06}", -year)
    } else {
        format!("+{year:06}")
    };
    format!(
        "{year}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        in_day / 3_600_000,
        in_day / 60_000 % 60,
        in_day / 1_000 % 60,
        in_day % 1_000
    )
}

/// usageLimits.ts:72-83.
fn meter(raw: Option<&Value>) -> Option<Meter> {
    let raw = raw.filter(|raw| is_record(raw))?;
    Some(Meter {
        percent: finite(raw.get("percent"))?,
        limited: raw.get("limited")?.as_bool()?,
        resets_at: instant(raw.get("resetsAt"))?,
    })
}

/// usageLimits.ts:85-103.
fn budget_model(raw: &Value) -> Option<BudgetModel> {
    if !is_record(raw) {
        return None;
    }
    let text = |key: &str| raw.get(key).and_then(Value::as_str).map(str::to_owned);
    let spent = match raw.get("spent") {
        None => None,
        Some(spent) => Some(finite(Some(spent))?),
    };
    Some(BudgetModel {
        provider_id: text("providerID")?,
        model_id: text("modelID")?,
        name: text("name")?,
        spent,
    })
}

/// usageLimits.ts:105-139.
fn budget(raw: &Value) -> Option<Budget> {
    if !is_record(raw) {
        return None;
    }
    let one_of = |key: &str, yes: &str, no: &str| match raw.get(key).and_then(Value::as_str) {
        Some(value) if value == yes => Some(true),
        Some(value) if value == no => Some(false),
        _ => None,
    };
    let models = raw
        .get("models")?
        .as_array()?
        .iter()
        .map(budget_model)
        .collect::<Option<Vec<_>>>()?;
    Some(Budget {
        id: raw.get("id")?.as_str()?.to_owned(),
        limit: finite(raw.get("limit"))?,
        spent: finite(raw.get("spent"))?,
        combined: one_of("scope", "combined", "each")?,
        per_model: one_of("per", "model", "set")?,
        all: one_of("coverage", "all", "models")?,
        models,
        shared: raw.get("shared")?.as_bool()?,
        resets_at: instant(raw.get("resetsAt"))?,
    })
}

/// usageLimits.ts:141-147: by kind, then id (`localeCompare`).
fn sort_windows(windows: &mut [Map<String, Value>]) {
    let key = |window: &Map<String, Value>, name: &str| {
        window
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    windows.sort_by(|left, right| {
        kind_order(&key(left, "kind"))
            .cmp(&kind_order(&key(right, "kind")))
            .then_with(|| locale_compare(&key(left, "id"), &key(right, "id")))
    });
}

/// What the answer said, before it becomes a snapshot.
enum Parsed {
    Clear,
    Windows(Vec<Map<String, Value>>),
}

/// usageLimits.ts:188-296: the body rules.
fn parse(body: &Value) -> Option<Parsed> {
    if !is_record(body)
        || !body.get("location").is_some_and(is_record)
        || !body
            .pointer("/location/directory")
            .is_some_and(Value::is_string)
    {
        return None;
    }
    let data = body.get("data")?;
    if data.is_null() {
        return Some(Parsed::Clear);
    }
    if !is_record(data)
        || !data.get("workspace").is_some_and(is_record)
        || !data.pointer("/workspace/id").is_some_and(Value::is_string)
    {
        return None;
    }
    let raw_budgets = data.get("budgets")?.as_array()?;
    let go = match data.get("go") {
        None => None,
        Some(go) if is_record(go) => Some([
            (
                "rolling",
                "session",
                "Session",
                Some(300),
                meter(go.get("rolling"))?,
            ),
            (
                "weekly",
                "weekly",
                "Weekly",
                Some(10_080),
                meter(go.get("weekly"))?,
            ),
            (
                "monthly",
                "monthly",
                "Monthly",
                None,
                meter(go.get("monthly"))?,
            ),
        ]),
        Some(_) => return None,
    };
    let budgets = raw_budgets.iter().map(budget).collect::<Option<Vec<_>>>()?;
    if go.is_none() && budgets.is_empty() {
        return Some(Parsed::Clear);
    }
    let mut windows = Vec::new();
    for (key, kind, label, duration, meter) in go.into_iter().flatten() {
        let mut window = json!({
            "id": format!("go_{key}"),
            "kind": kind,
            "label": format!("Go · {label}"),
            "usedPercent": if meter.limited { 100.0 } else { clamp_percent(meter.percent) },
            "resetsAt": iso_time(meter.resets_at),
        });
        if let Some(duration) = duration {
            window["windowDurationMins"] = json!(duration);
        }
        windows.push(window);
    }
    for budget in &budgets {
        let scope = if budget.shared || budget.combined {
            "Shared"
        } else {
            "Individual"
        };
        if budget.per_model
            && !budget.all
            && !budget.models.is_empty()
            && budget.models.iter().all(|model| model.spent.is_some())
        {
            for model in &budget.models {
                windows.push(json!({
                    "id": format!("budget_{}_{}_{}", budget.id, model.provider_id, model.model_id),
                    "kind": "other",
                    "label": format!("Console · {scope} · {}", model.name),
                    "modelIds": [format!("{}/{}", model.provider_id, model.model_id)],
                    "usedPercent": budget_percent(model.spent.unwrap_or(budget.spent), budget.limit),
                    "resetsAt": iso_time(budget.resets_at),
                }));
            }
            continue;
        }
        let covered = if budget.all {
            "All spend".to_owned()
        } else {
            let names: Vec<&str> = budget
                .models
                .iter()
                .map(|model| model.name.as_str())
                .collect();
            let joined = names.join(", ");
            if joined.is_empty() {
                "Models".to_owned()
            } else {
                joined
            }
        };
        let most_used = if budget.per_model {
            " · Most used model"
        } else {
            ""
        };
        let mut window = json!({
            "id": format!("budget_{}", budget.id),
            "kind": "other",
            "label": format!("Console · {scope} · {covered}{most_used}"),
            "usedPercent": budget_percent(budget.spent, budget.limit),
            "resetsAt": iso_time(budget.resets_at),
        });
        if budget.per_model {
            window["modelIds"] = json!([]);
        } else if !budget.all {
            window["modelIds"] = json!(
                budget
                    .models
                    .iter()
                    .map(|model| format!("{}/{}", model.provider_id, model.model_id))
                    .collect::<Vec<_>>()
            );
        }
        windows.push(window);
    }
    Some(Parsed::Windows(
        windows
            .into_iter()
            .filter_map(|window| match window {
                Value::Object(map) => Some(map),
                _ => None,
            })
            .collect(),
    ))
}

/// usageLimits.ts:154-300 `readOpenCode2ServerUsageLimits` over the runtime's authenticated
/// client (`fetchServer`: redirects refused). None = 404 / 405 / `200 text/html` only.
pub(super) async fn read(
    http: &Http,
    directory: Option<&str>,
    instance_id: &str,
    checked_at: &str,
    timeout: Duration,
) -> Option<UsageReport> {
    let unavailable = || {
        Some(UsageReport::Snapshot(unavailable_usage_snapshot(
            instance_id.to_owned().into(),
            checked_at.to_owned(),
        )))
    };
    let timeout = timeout.min(TIMEOUT);
    if timeout.is_zero() {
        return unavailable();
    }
    let mut request = Request::get("/api/experimental/usage/limits")
        .timeout(timeout)
        .max_bytes(MAX_USAGE_BODY_BYTES);
    if let Some(directory) = directory {
        request = request.query("location[directory]", directory);
    }
    let Ok(Ok(reply)) = tokio::time::timeout(timeout, http.send(request)).await else {
        return unavailable();
    };
    if matches!(reply.status, 404 | 405)
        || (reply.status == 200 && reply.content_type.as_deref() == Some("text/html"))
    {
        return None;
    }
    if !(200..300).contains(&reply.status) {
        return unavailable();
    }
    let Ok(body) = read_bounded_json(&reply.body, MAX_USAGE_BODY_BYTES) else {
        return unavailable();
    };
    match parse(&body) {
        None => unavailable(),
        Some(Parsed::Clear) => Some(UsageReport::Clear),
        Some(Parsed::Windows(mut windows)) => {
            sort_windows(&mut windows);
            let snapshot = json!({
                "providerInstanceId": instance_id,
                "checkedAt": checked_at,
                "windows": windows,
            });
            match serde_json::from_value(snapshot) {
                Ok(snapshot) => Some(UsageReport::Snapshot(snapshot)),
                Err(_) => unavailable(),
            }
        }
    }
}

#[cfg(test)]
#[path = "usage_limits_tests.rs"]
mod tests;
