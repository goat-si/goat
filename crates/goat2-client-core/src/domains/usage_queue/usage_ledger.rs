//! Single-environment usage & quota ledger projection (`MIG-15`).
//!
//! Aligns iOS (`LiveGoatCoreClient+Usage.swift`) and Android (`UsageModels.kt`).

use std::collections::{BTreeMap, HashSet};

use serde_json::{Map, Value};

use super::UsageQueueError;
use super::time::{calculate_reset_countdown, parse_rfc3339_epoch_ms, parse_ymd_to_epoch_days};
use super::usage_types::{
    UsageBucket, UsageEnvironmentSummary, UsageLimitAccount, UsageLimitStatus, UsageLimitWindow,
    UsageLimitWindowKind, UsageModelRow, UsageProviderAmount, UsageProviderKind, UsageResetCredits,
    UsageTotals,
};
use super::usage_widget::is_valid_hex_color;

/// No agent history predates this day. A window that starts here or earlier covers all time.
pub const USAGE_ALL_TIME_SINCE_DAY: &str = "2000-01-01";

/// Projects a raw `query_usage` RPC JSON payload into a canonical `UsageEnvironmentSummary`.
#[allow(clippy::too_many_arguments)] // reason: mirrors iOS/Android ledger projection signature without redundant input wrapper
pub fn project_usage_environment_ledger(
    environment_id: &str,
    label: &str,
    raw_ledger_json: &str,
    since_day: &str,
    until_day: &str,
    now_epoch_ms: i64,
    fallback_limits_json: Option<&str>,
) -> Result<UsageEnvironmentSummary, UsageQueueError> {
    let env_id = environment_id.trim();
    if env_id.is_empty() {
        return Err(UsageQueueError::invalid_input(
            "environmentId",
            "must be non-empty",
        ));
    }
    let root: Value = if raw_ledger_json.trim().is_empty() {
        Value::Object(Map::new())
    } else {
        serde_json::from_str(raw_ledger_json)
            .map_err(|err| UsageQueueError::invalid_json(err.to_string()))?
    };
    let root_obj = root
        .as_object()
        .ok_or_else(|| UsageQueueError::invalid_json("ledger root must be a JSON object"))?;

    let ledger = root_obj
        .get("usageLedger")
        .and_then(Value::as_object)
        .unwrap_or(root_obj);

    let bucket = select_usage_bucket(ledger, since_day, until_day);
    let session_count = bucket
        .get("bySession")
        .and_then(Value::as_array)
        .map_or(0, |arr| i32::try_from(arr.len()).unwrap_or(i32::MAX));
    let totals = parse_usage_totals(
        bucket.get("totals").and_then(Value::as_object),
        session_count,
    );
    let providers = parse_usage_providers(bucket.get("byProvider").and_then(Value::as_array));
    let models = parse_usage_models(bucket.get("byModel").and_then(Value::as_array));
    let daily = parse_usage_daily(
        bucket.get("byDay").and_then(Value::as_array),
        since_day,
        until_day,
    );
    let today_bucket = ledger
        .get("today")
        .and_then(Value::as_object)
        .unwrap_or(bucket);
    let hourly = parse_usage_hourly(today_bucket.get("byHour").and_then(Value::as_array));

    let inline_rows = ledger
        .get("limits")
        .and_then(Value::as_array)
        .or_else(|| root_obj.get("limits").and_then(Value::as_array))
        .or_else(|| ledger.get("providerLimits").and_then(Value::as_array));
    let inline_limits = parse_usage_limits(inline_rows, label, now_epoch_ms);

    let fallback_limits = match fallback_limits_json {
        Some(raw) if !raw.trim().is_empty() => {
            let parsed: Value = serde_json::from_str(raw)
                .map_err(|err| UsageQueueError::invalid_json(err.to_string()))?;
            let rows = parsed.as_array().ok_or_else(|| {
                UsageQueueError::invalid_json("fallbackLimitsJson must be a JSON array")
            })?;
            parse_usage_limits(Some(rows), label, now_epoch_ms)
        }
        _ => Vec::new(),
    };
    let limits = merge_usage_limits(inline_limits, fallback_limits);

    let configured_widget_providers: Vec<UsageProviderKind> = root_obj
        .get("configuredWidgetProviders")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().and_then(UsageProviderKind::parse_alias))
                .collect()
        })
        .unwrap_or_default();

    let hub_enabled = root_obj
        .get("hubEnabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let connected = root_obj
        .get("connected")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let enabled = root_obj
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    let has_summary =
        totals.total_tokens > 0 || !daily.is_empty() || !providers.is_empty() || !limits.is_empty();

    Ok(UsageEnvironmentSummary {
        environment_id: env_id.to_owned(),
        label: label.trim().to_owned(),
        enabled,
        connected,
        hub_enabled,
        has_summary,
        totals,
        providers,
        models,
        daily,
        hourly,
        limits,
        configured_widget_providers,
    })
}

fn select_usage_bucket<'a>(
    ledger: &'a Map<String, Value>,
    since_day: &str,
    until_day: &str,
) -> &'a Map<String, Value> {
    if (!since_day.is_empty() && since_day <= USAGE_ALL_TIME_SINCE_DAY)
        && let Some(all) = ledger.get("all").and_then(Value::as_object)
    {
        return all;
    }
    if !since_day.is_empty()
        && since_day == until_day
        && let Some(today) = ledger.get("today").and_then(Value::as_object)
    {
        return today;
    }
    let span = day_span(since_day, until_day);
    if span <= 7
        && let Some(w) = ledger.get("week7d").and_then(Value::as_object)
    {
        return w;
    }
    if span <= 31
        && let Some(m) = ledger.get("month30d").and_then(Value::as_object)
    {
        return m;
    }
    if span <= 92
        && let Some(q) = ledger.get("quarter90d").and_then(Value::as_object)
    {
        return q;
    }
    ledger
        .get("all")
        .and_then(Value::as_object)
        .or_else(|| ledger.get("month30d").and_then(Value::as_object))
        .or_else(|| ledger.get("week7d").and_then(Value::as_object))
        .or_else(|| ledger.get("today").and_then(Value::as_object))
        .unwrap_or(ledger)
}

fn day_span(since_day: &str, until_day: &str) -> i64 {
    match (
        parse_ymd_to_epoch_days(since_day),
        parse_ymd_to_epoch_days(until_day),
    ) {
        (Some(s), Some(u)) => (u - s + 1).max(1),
        _ => 30,
    }
}

fn json_i64(value: Option<&Value>) -> i64 {
    match value {
        Some(Value::Number(n)) => {
            if let Some(i) = n.as_i64() {
                i
            } else if let Some(u) = n.as_u64() {
                i64::try_from(u).unwrap_or(i64::MAX)
            } else if let Some(f) = n.as_f64() {
                if f.is_finite() {
                    f.round().clamp(i64::MIN as f64, i64::MAX as f64) as i64
                } else {
                    0
                }
            } else {
                0
            }
        }
        _ => 0,
    }
}

fn json_i32(value: Option<&Value>) -> i32 {
    let v = json_i64(value);
    i32::try_from(v.clamp(i64::from(i32::MIN), i64::from(i32::MAX))).unwrap_or(0)
}

fn json_f64(value: Option<&Value>) -> f64 {
    match value {
        Some(Value::Number(n)) => n.as_f64().filter(|f| f.is_finite()).unwrap_or(0.0),
        _ => 0.0,
    }
}

fn parse_optional_timestamp_ms(value: Option<&Value>) -> Option<i64> {
    match value {
        Some(Value::String(s)) => parse_rfc3339_epoch_ms(s).ok(),
        Some(Value::Number(_)) => {
            let ms = json_i64(value);
            (ms > 0).then_some(ms)
        }
        _ => None,
    }
}

fn resolved_cost_usd(agg: &Map<String, Value>) -> f64 {
    let eff = json_f64(agg.get("effectiveCostUsd"));
    if eff > 0.0 {
        eff
    } else {
        json_f64(agg.get("estimatedCostUsd")).max(0.0)
    }
}

/// None when no event had a price, as `priceLedgerAggregate` in packages/usage-model/src/ledger.ts decides.
fn known_cost_usd(agg: &Map<String, Value>) -> Option<f64> {
    let cost = resolved_cost_usd(agg);
    let priced =
        json_i64(agg.get("pricedEventCount")) > 0 || json_f64(agg.get("reportedCostUsd")) > 0.0;
    (priced || cost > 0.0).then_some(cost)
}

fn parse_usage_totals(agg: Option<&Map<String, Value>>, session_count: i32) -> UsageTotals {
    let Some(agg) = agg else {
        return UsageTotals {
            sessions: session_count.max(0),
            ..UsageTotals::default()
        };
    };
    let events = json_i32(agg.get("eventCount")).max(0);
    let unpriced = json_i32(agg.get("unpricedEventCount")).clamp(0, events);
    let unpriced_share = if events > 0 {
        f64::from(unpriced) / f64::from(events)
    } else {
        0.0
    };
    UsageTotals {
        total_tokens: json_i64(agg.get("totalTokens")).max(0),
        cost_usd: resolved_cost_usd(agg),
        sessions: session_count.max(0),
        cached_input_tokens: json_i64(agg.get("cacheReadTokens")).max(0),
        uncached_input_tokens: json_i64(agg.get("inputTokens")).max(0),
        cache_creation_tokens: json_i64(agg.get("cacheWriteTokens")).max(0),
        output_tokens: json_i64(agg.get("outputTokens")).max(0),
        reasoning_tokens: json_i64(agg.get("reasoningTokens")).max(0),
        cache_savings_usd: json_f64(agg.get("cacheSavingsUsd")).max(0.0),
        unpriced_share,
        records: events,
    }
}

fn parse_usage_providers(rows: Option<&Vec<Value>>) -> Vec<UsageProviderAmount> {
    let mut by_provider: BTreeMap<UsageProviderKind, UsageProviderAmount> = BTreeMap::new();
    for row in rows.into_iter().flatten() {
        let Some(obj) = row.as_object() else { continue };
        let Some(provider) = obj
            .get("provider")
            .and_then(Value::as_str)
            .and_then(UsageProviderKind::parse_alias)
        else {
            continue;
        };
        let Some(agg) = obj.get("aggregate").and_then(Value::as_object) else {
            continue;
        };
        let tokens = json_i64(agg.get("totalTokens")).max(0);
        let cost = resolved_cost_usd(agg);
        let sessions = json_i32(obj.get("sessionCount")).max(0);
        let entry = by_provider.entry(provider).or_insert(UsageProviderAmount {
            provider,
            total_tokens: 0,
            cost_usd: 0.0,
            sessions: 0,
        });
        entry.total_tokens = entry.total_tokens.saturating_add(tokens);
        entry.cost_usd += cost;
        entry.sessions = entry.sessions.saturating_add(sessions);
    }
    let mut out: Vec<UsageProviderAmount> = by_provider.into_values().collect();
    out.sort_by_key(|p| p.provider.display_rank());
    out
}

fn parse_usage_models(rows: Option<&Vec<Value>>) -> Vec<UsageModelRow> {
    let mut by_id: BTreeMap<String, UsageModelRow> = BTreeMap::new();
    for row in rows.into_iter().flatten() {
        let Some(obj) = row.as_object() else { continue };
        let Some(provider) = obj
            .get("provider")
            .and_then(Value::as_str)
            .and_then(UsageProviderKind::parse_alias)
        else {
            continue;
        };
        let Some(model) = obj
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|m| !m.is_empty())
        else {
            continue;
        };
        let Some(agg) = obj.get("aggregate").and_then(Value::as_object) else {
            continue;
        };
        let id = format!("{}:{model}", provider.id());
        let tokens = json_i64(agg.get("totalTokens")).max(0);
        let cost = known_cost_usd(agg);
        let entry = by_id.entry(id.clone()).or_insert_with(|| UsageModelRow {
            id,
            provider,
            model: model.to_owned(),
            total_tokens: 0,
            cost_usd: None,
        });
        entry.total_tokens = entry.total_tokens.saturating_add(tokens);
        if let Some(cost) = cost {
            entry.cost_usd = Some((entry.cost_usd.unwrap_or(0.0) + cost).min(f64::MAX));
        }
    }
    let mut out: Vec<UsageModelRow> = by_id.into_values().collect();
    out.sort_by(|a, b| {
        b.total_tokens
            .cmp(&a.total_tokens)
            .then_with(|| a.id.cmp(&b.id))
    });
    out
}

fn parse_usage_daily(
    rows: Option<&Vec<Value>>,
    since_day: &str,
    until_day: &str,
) -> Vec<UsageBucket> {
    let mut grouped: BTreeMap<
        String,
        (
            i64,
            f64,
            i32,
            BTreeMap<UsageProviderKind, UsageProviderAmount>,
        ),
    > = BTreeMap::new();
    for row in rows.into_iter().flatten() {
        let Some(obj) = row.as_object() else { continue };
        let Some(day) = obj.get("day").and_then(Value::as_str) else {
            continue;
        };
        if !since_day.is_empty() && day < since_day {
            continue;
        }
        if !until_day.is_empty() && day > until_day {
            continue;
        }
        let Some(agg) = obj.get("aggregate").and_then(Value::as_object) else {
            continue;
        };
        let tokens = json_i64(agg.get("totalTokens")).max(0);
        let cost = resolved_cost_usd(agg);
        let sessions = json_i32(obj.get("sessionCount")).max(0);
        let entry = grouped
            .entry(day.to_owned())
            .or_insert_with(|| (0, 0.0, 0, BTreeMap::new()));
        entry.0 = entry.0.saturating_add(tokens);
        entry.1 += cost;
        entry.2 = entry.2.saturating_add(sessions);
        if let Some(provider) = obj
            .get("provider")
            .and_then(Value::as_str)
            .and_then(UsageProviderKind::parse_alias)
        {
            let p_entry = entry.3.entry(provider).or_insert(UsageProviderAmount {
                provider,
                total_tokens: 0,
                cost_usd: 0.0,
                sessions: 0,
            });
            p_entry.total_tokens = p_entry.total_tokens.saturating_add(tokens);
            p_entry.cost_usd += cost;
            p_entry.sessions = p_entry.sessions.saturating_add(sessions);
        }
    }
    grouped
        .into_iter()
        .map(|(key, (total_tokens, cost_usd, sessions, providers))| {
            let mut by_provider: Vec<UsageProviderAmount> = providers.into_values().collect();
            by_provider.sort_by_key(|p| p.provider.display_rank());
            UsageBucket {
                key,
                total_tokens,
                cost_usd,
                sessions,
                by_provider,
            }
        })
        .collect()
}

fn parse_usage_hourly(rows: Option<&Vec<Value>>) -> Vec<UsageBucket> {
    let mut grouped: BTreeMap<
        String,
        (
            i64,
            f64,
            i32,
            BTreeMap<UsageProviderKind, UsageProviderAmount>,
        ),
    > = BTreeMap::new();
    for row in rows.into_iter().flatten() {
        let Some(obj) = row.as_object() else { continue };
        let Some(hour) = obj.get("hour").and_then(Value::as_str) else {
            continue;
        };
        let Some(agg) = obj.get("aggregate").and_then(Value::as_object) else {
            continue;
        };
        let tokens = json_i64(agg.get("totalTokens")).max(0);
        let cost = resolved_cost_usd(agg);
        let sessions = json_i32(obj.get("sessionCount")).max(0);
        let entry = grouped
            .entry(hour.to_owned())
            .or_insert_with(|| (0, 0.0, 0, BTreeMap::new()));
        entry.0 = entry.0.saturating_add(tokens);
        entry.1 += cost;
        entry.2 = entry.2.saturating_add(sessions);
        if let Some(provider) = obj
            .get("provider")
            .and_then(Value::as_str)
            .and_then(UsageProviderKind::parse_alias)
        {
            let p_entry = entry.3.entry(provider).or_insert(UsageProviderAmount {
                provider,
                total_tokens: 0,
                cost_usd: 0.0,
                sessions: 0,
            });
            p_entry.total_tokens = p_entry.total_tokens.saturating_add(tokens);
            p_entry.cost_usd += cost;
            p_entry.sessions = p_entry.sessions.saturating_add(sessions);
        }
    }
    grouped
        .into_iter()
        .map(|(key, (total_tokens, cost_usd, sessions, providers))| {
            let mut by_provider: Vec<UsageProviderAmount> = providers.into_values().collect();
            by_provider.sort_by_key(|p| p.provider.display_rank());
            UsageBucket {
                key,
                total_tokens,
                cost_usd,
                sessions,
                by_provider,
            }
        })
        .collect()
}

fn parse_usage_limits(
    rows: Option<&Vec<Value>>,
    machine_label: &str,
    now_epoch_ms: i64,
) -> Vec<UsageLimitAccount> {
    let mut accounts = Vec::new();
    let trimmed_machine = machine_label.trim();
    for row in rows.into_iter().flatten() {
        let Some(obj) = row.as_object() else { continue };
        let provider_raw = obj
            .get("provider")
            .and_then(Value::as_str)
            .or_else(|| obj.get("driver").and_then(Value::as_str))
            .or_else(|| obj.get("providerInstanceId").and_then(Value::as_str));
        let Some(provider) = provider_raw.and_then(UsageProviderKind::parse_alias) else {
            continue;
        };
        let suppress_aside = is_aside_row(obj);
        let gemini_only = is_antigravity_row(obj);
        let non_empty_str = |key: &str| {
            obj.get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        };
        let id = non_empty_str("accountKey")
            .or_else(|| non_empty_str("id"))
            .or_else(|| non_empty_str("providerInstanceId"))
            .unwrap_or_else(|| provider.id())
            .to_owned();
        let name_raw = obj
            .get("name")
            .and_then(Value::as_str)
            .or_else(|| obj.get("displayName").and_then(Value::as_str))
            .unwrap_or_else(|| provider.label())
            .trim();
        let name = if name_raw.is_empty() {
            provider.label().to_owned()
        } else {
            name_raw.to_owned()
        };

        let checked_at_epoch_ms = parse_optional_timestamp_ms(obj.get("checkedAt"))
            .or_else(|| parse_optional_timestamp_ms(obj.get("observedAtEpochMs")));

        let windows: Vec<UsageLimitWindow> = if suppress_aside {
            Vec::new()
        } else {
            obj.get("windows")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|w| parse_limit_window(w, now_epoch_ms, checked_at_epoch_ms))
                        .filter(|w| !gemini_only || is_gemini_window(w))
                        .collect()
                })
                .unwrap_or_default()
        };

        let has_exhausted = windows
            .iter()
            .any(|w| w.exhausted == Some(true) || w.used_percent >= 100.0);
        let status_raw = obj
            .get("status")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase());
        let status = if suppress_aside {
            match status_raw.as_deref() {
                Some("ready" | "ok" | "available" | "blocked" | "exhausted" | "limited") => {
                    UsageLimitStatus::Ready
                }
                Some("paused") => UsageLimitStatus::Paused,
                Some("reauth" | "unauthenticated") => UsageLimitStatus::Reauth,
                _ => UsageLimitStatus::Unknown,
            }
        } else {
            match status_raw.as_deref() {
                Some("ready" | "ok" | "available") => {
                    if has_exhausted {
                        UsageLimitStatus::Blocked
                    } else {
                        UsageLimitStatus::Ready
                    }
                }
                Some("blocked" | "exhausted" | "limited") => UsageLimitStatus::Blocked,
                Some("paused") => UsageLimitStatus::Paused,
                Some("reauth" | "unauthenticated") => UsageLimitStatus::Reauth,
                _ => {
                    if windows.is_empty() {
                        UsageLimitStatus::Unknown
                    } else if has_exhausted {
                        UsageLimitStatus::Blocked
                    } else {
                        UsageLimitStatus::Ready
                    }
                }
            }
        };

        let reset_credits = obj
            .get("resetCredits")
            .and_then(Value::as_object)
            .map(|rc| UsageResetCredits {
                available_count: json_i32(rc.get("availableCount")).max(0),
                expires_in: rc
                    .get("expiresIn")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned),
                can_manage: rc
                    .get("canManage")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            });

        let email = obj
            .get("accountLabel")
            .and_then(Value::as_str)
            .or_else(|| obj.get("email").and_then(Value::as_str))
            .map(ToOwned::to_owned);
        let plan = obj
            .get("plan")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let note = obj
            .get("note")
            .and_then(Value::as_str)
            .or_else(|| obj.get("statusDetail").and_then(Value::as_str))
            .map(ToOwned::to_owned);
        let accent_hex = obj
            .get("accentHex")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|hex| is_valid_hex_color(hex))
            .map(ToOwned::to_owned);

        accounts.push(UsageLimitAccount {
            id,
            provider,
            name,
            email,
            plan,
            status,
            release_at_epoch_ms: parse_optional_timestamp_ms(obj.get("releaseAt")),
            note,
            windows,
            reset_credits,
            signed_in_labels: if trimmed_machine.is_empty() {
                Vec::new()
            } else {
                vec![trimmed_machine.to_owned()]
            },
            source_label: (!trimmed_machine.is_empty()).then(|| trimmed_machine.to_owned()),
            zero_spend_cap: obj.get("zeroSpendCap").and_then(Value::as_bool),
            checked_at_epoch_ms,
            aggregated: obj
                .get("aggregated")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            accent_hex,
        });
    }
    accounts
}

fn is_aside_name(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.eq_ignore_ascii_case("aside") {
        return true;
    }
    let Some(rest) = trimmed
        .get(..5)
        .filter(|prefix| prefix.eq_ignore_ascii_case("aside"))
        .and_then(|_| trimmed.get(5..))
    else {
        return false;
    };
    matches!(rest.as_bytes().first(), Some(b'-' | b'_' | b':')) && rest.len() > 1
}

/// Whether the row is an Aside reading. Aside usually runs models through external provider
/// connections rather than its built-in subscription, so its built-in quota windows are never shown
/// or treated as blocking (owner, 2026-12-29). Recognizes numbered/suffixed Aside accounts
/// (`aside-2`, `aside_2`, `aside:2`, `aside-acp`, `aside_acp`). Twin: `shownQuotaWindows` in
/// `packages/goat2-client/src/shared/antigravityQuota.ts`.
fn is_aside_row(row: &Map<String, Value>) -> bool {
    let field = |key: &str| {
        row.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    if let Some(driver) = field("driver") {
        return is_aside_name(driver);
    }
    field("provider").is_some_and(is_aside_name)
        || field("providerInstanceId").is_some_and(is_aside_name)
}

/// Whether the row is an Antigravity reading. `gemini` and `google` name the same provider kind, but such
/// a row has no Claude and GPT pool to leave out.
fn is_antigravity_row(row: &Map<String, Value>) -> bool {
    let is = |key: &str| {
        row.get(key)
            .and_then(Value::as_str)
            .map(|name| name.trim().eq_ignore_ascii_case("antigravity"))
    };
    match (is("provider"), is("driver")) {
        (None, None) => is("providerInstanceId") == Some(true),
        (provider, driver) => provider == Some(true) || driver == Some(true),
    }
}

/// Antigravity shows its Gemini quota only, never the pool of the Claude and GPT models it also serves
/// (owner, 2026-12-26). Twin: `shownQuotaWindows` in `packages/goat2-client/src/shared/antigravityQuota.ts`.
fn is_gemini_window(window: &UsageLimitWindow) -> bool {
    let gemini = |text: &str| text.trim_start().to_ascii_lowercase().starts_with("gemini");
    gemini(&window.id) || gemini(&window.label)
}

fn parse_limit_window(
    value: &Value,
    now_epoch_ms: i64,
    account_checked_at_ms: Option<i64>,
) -> Option<UsageLimitWindow> {
    let obj = value.as_object()?;
    let id = obj.get("id").and_then(Value::as_str)?.trim();
    let label = obj.get("label").and_then(Value::as_str)?.trim();
    if id.is_empty() || label.is_empty() {
        return None;
    }
    let used_percent = json_f64(obj.get("usedPercent")).clamp(0.0, 100.0);
    let remaining_percent = ((100.0 - used_percent).round() as i32).clamp(0, 100);
    let resets_at_epoch_ms = parse_optional_timestamp_ms(obj.get("resetsAt"))
        .or_else(|| parse_optional_timestamp_ms(obj.get("resetsAtEpochMs")));
    let observed_at_epoch_ms = parse_optional_timestamp_ms(obj.get("observedAt"))
        .or_else(|| parse_optional_timestamp_ms(obj.get("observedAtEpochMs")))
        .or(account_checked_at_ms);
    let window_duration_mins = obj.get("windowDurationMins").and_then(|v| {
        let mins = json_i32(Some(v));
        (mins > 0).then_some(mins)
    });
    let restores_percent = obj
        .get("restoresPercent")
        .filter(|v| v.is_number())
        .map(|v| json_i32(Some(v)).clamp(0, 100));
    let kind = UsageLimitWindowKind::parse_opt(obj.get("kind").and_then(Value::as_str));
    let exhausted = obj.get("exhausted").and_then(Value::as_bool);
    let countdown = resets_at_epoch_ms.and_then(|target_ms| {
        calculate_reset_countdown(
            None,
            Some(target_ms),
            now_epoch_ms,
            observed_at_epoch_ms,
            window_duration_mins,
        )
        .ok()
    });

    Some(UsageLimitWindow {
        id: id.to_owned(),
        label: label.to_owned(),
        kind,
        used_percent,
        remaining_percent,
        resets_at_epoch_ms,
        window_duration_mins,
        restores_percent,
        observed_at_epoch_ms,
        exhausted,
        countdown,
    })
}

fn merge_usage_limits(
    mut primary: Vec<UsageLimitAccount>,
    fallback: Vec<UsageLimitAccount>,
) -> Vec<UsageLimitAccount> {
    let mut seen: HashSet<String> = primary
        .iter()
        .map(|a| format!("{}:{}", a.provider.id(), a.id.trim().to_ascii_lowercase()))
        .collect();
    for item in fallback {
        let key = format!(
            "{}:{}",
            item.provider.id(),
            item.id.trim().to_ascii_lowercase()
        );
        if seen.insert(key) {
            primary.push(item);
        }
    }
    primary
}
