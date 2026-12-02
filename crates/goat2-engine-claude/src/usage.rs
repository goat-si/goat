//! Context usage for the live meter (v1 `ClaudeContextUsage.ts`, `ClaudeCompactSettings.ts`,
//! `ClaudeReportedContext.ts` and `emitContextUsage` in `ClaudeAdapterV2.ts:2779-2830` at
//! `916b5ccc1b2`).
//!
//! `usedTokens` is the size of the current request's context (input + cache + output of the
//! latest root message), not a session total; `maxTokens` is the model's context window and
//! `autoCompactThreshold` the point Claude compacts at. An update without input is a placeholder
//! and is skipped. Cost is Claude's `total_cost_usd`, only when a result reports it.

use std::path::{Path, PathBuf};

use goat2_contracts::{
    ProviderInstanceId, ProviderUsageSnapshot, ProviderUsageStatus, ProviderUsageWindow,
    ThreadTokenUsageSnapshot, TokenUsageCost, UsageWindowKind,
};
use serde_json::{Map, Value};

/// v1 `claudeUsageLimits.ts:19-20`: five-hour session and seven-day weekly window lengths.
pub const SESSION_WINDOW_MINS: u64 = 5 * 60;
pub const WEEKLY_WINDOW_MINS: u64 = 7 * 24 * 60;

/// v1 `claudeUsageLimits.ts:30`: streamed bucket type for model-scoped overage allowances.
const OVERAGE_INCLUDED_EVENT_TYPE: &str = "seven_day_overage_included";
const SCOPED_WINDOW_PREFIX: &str = "seven_day_";

/// Probed display names reused when live `rate_limit_event` frames arrive for model-scoped buckets
/// (v1 `ClaudeScopedLimitNames`, `claudeUsageLimits.ts:41-43`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClaudeScopedLimitNames {
    pub overage_included: Option<String>,
}

/// Result of parsing Claude's `get_usage` control response (v1 `claudeUsageResponseToLimits`,
/// `claudeUsageLimits.ts:169-215`).
#[derive(Debug, Clone, PartialEq)]
pub enum ClaudeUsageProbeOutcome {
    /// Rate limits are supported for this account (snapshot may have `status: Unavailable` if
    /// `rate_limits_available` was true without a `rate_limits` payload).
    Snapshot {
        snapshot: ProviderUsageSnapshot,
        names: ClaudeScopedLimitNames,
    },
    /// Account does not expose subscription rate limits (`rate_limits_available: false`).
    Unsupported,
}

/// Clamp a percentage to `[0.0, 100.0]` (v1 `clampPercent`).
pub fn clamp_percent(value: f64) -> f64 {
    value.clamp(0.0, 100.0)
}

/// v1 `scopeToken` (`claudeUsageLimits.ts:50`): lowercase, non-alphanumeric runs -> `_`.
pub fn scope_token(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut in_sep = false;
    for ch in name.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() {
            out.push(lower);
            in_sep = false;
        } else if !in_sep {
            out.push('_');
            in_sep = true;
        }
    }
    out
}

/// v1 `scopedWindowId` (`claudeUsageLimits.ts:52-54`).
pub fn scoped_window_id(display_name: &str) -> String {
    format!("{SCOPED_WINDOW_PREFIX}{}", scope_token(display_name))
}

fn make_standard_window(
    id: &str,
    used_percent: f64,
    resets_at: Option<String>,
) -> Option<ProviderUsageWindow> {
    let (kind, label, window_duration_mins) = match id {
        "five_hour" => (UsageWindowKind::Session, "Session", SESSION_WINDOW_MINS),
        "seven_day" => (UsageWindowKind::Weekly, "Weekly", WEEKLY_WINDOW_MINS),
        _ => return None,
    };
    Some(ProviderUsageWindow {
        id: id.to_owned(),
        kind,
        label: label.to_owned(),
        model_ids: None,
        used_percent: clamp_percent(used_percent),
        resets_at,
        window_duration_mins: Some(window_duration_mins),
        exhausted: None,
        observed_at: None,
    })
}

fn scoped_window(
    display_name: &str,
    used_percent: f64,
    resets_at: Option<String>,
) -> ProviderUsageWindow {
    ProviderUsageWindow {
        id: scoped_window_id(display_name),
        kind: UsageWindowKind::Weekly,
        label: format!("Weekly · {display_name}"),
        model_ids: None,
        used_percent: clamp_percent(used_percent),
        resets_at,
        window_duration_mins: Some(WEEKLY_WINDOW_MINS),
        exhausted: None,
        observed_at: None,
    }
}

fn percent_from_amounts(used: Option<f64>, limit: Option<f64>) -> Option<f64> {
    let (used, limit) = (used?, limit?);
    if !used.is_finite() || !limit.is_finite() || used < 0.0 || limit <= 0.0 {
        return None;
    }
    let percent = (used / limit) * 100.0;
    percent.is_finite().then(|| clamp_percent(percent))
}

fn read_spend_money(value: Option<&Value>) -> Option<(u64, &str, u64)> {
    let obj = value?.as_object()?;
    let amount_minor = obj.get("amount_minor")?.as_u64()?;
    let currency = obj
        .get("currency")?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let exponent = obj.get("exponent")?.as_u64()?;
    Some((amount_minor, currency, exponent))
}

/// v1 `readSpendPercent` (`claudeUsageLimits.ts:90-111`).
fn read_spend_percent(rate_limits: &Map<String, Value>) -> Option<f64> {
    if let Some(spend) = rate_limits.get("spend").and_then(Value::as_object)
        && spend.get("enabled").and_then(Value::as_bool) == Some(true)
        && let (Some((used_minor, used_cur, used_exp)), Some((limit_minor, limit_cur, limit_exp))) = (
            read_spend_money(spend.get("used")),
            read_spend_money(spend.get("limit")),
        )
        && used_cur == limit_cur
        && used_exp == limit_exp
        && let Some(percent) =
            percent_from_amounts(Some(used_minor as f64), Some(limit_minor as f64))
    {
        return Some(percent);
    }

    let extra = rate_limits.get("extra_usage")?.as_object()?;
    if extra.get("is_enabled").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let percent = percent_from_amounts(
        extra.get("used_credits").and_then(Value::as_f64),
        extra.get("monthly_limit").and_then(Value::as_f64),
    )
    .or_else(|| extra.get("utilization").and_then(Value::as_f64))?;
    (percent.is_finite() && percent >= 0.0).then(|| clamp_percent(percent))
}

/// Unavailable usage snapshot when a probe fails transiently on an authenticated account.
pub fn unavailable_usage_snapshot(
    provider_instance_id: ProviderInstanceId,
    checked_at: String,
    status_detail: Option<String>,
) -> ProviderUsageSnapshot {
    ProviderUsageSnapshot {
        provider_instance_id,
        account_id: None,
        checked_at,
        windows: Vec::new(),
        status: Some(ProviderUsageStatus::Unavailable),
        status_detail,
    }
}

/// Parse `get_usage` control response (percentages are already `0..=100`;
/// v1 `claudeUsageResponseToLimits`, `claudeUsageLimits.ts:169-215`).
pub fn claude_usage_response_to_outcome(
    provider_instance_id: ProviderInstanceId,
    response: &Value,
    checked_at: String,
) -> ClaudeUsageProbeOutcome {
    let available = response
        .get("rate_limits_available")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !available {
        return ClaudeUsageProbeOutcome::Unsupported;
    }
    let Some(rate_limits) = response.get("rate_limits").and_then(Value::as_object) else {
        return ClaudeUsageProbeOutcome::Snapshot {
            snapshot: unavailable_usage_snapshot(
                provider_instance_id,
                checked_at,
                Some("Claude usage response omitted rate limits".to_owned()),
            ),
            names: ClaudeScopedLimitNames::default(),
        };
    };

    let mut windows = Vec::new();
    for id in ["five_hour", "seven_day"] {
        let Some(entry) = rate_limits.get(id).and_then(Value::as_object) else {
            continue;
        };
        let Some(utilization) = entry
            .get("utilization")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite())
        else {
            continue;
        };
        let resets_at = entry
            .get("resets_at")
            .and_then(Value::as_str)
            .and_then(crate::util::normalize_rfc3339);
        if let Some(window) = make_standard_window(id, utilization, resets_at) {
            windows.push(window);
        }
    }

    let mut overage_included: Option<String> = None;
    if let Some(model_scoped) = rate_limits.get("model_scoped").and_then(Value::as_array) {
        for entry in model_scoped {
            let Some(obj) = entry.as_object() else {
                continue;
            };
            let Some(display_name) = obj.get("display_name").and_then(Value::as_str) else {
                continue;
            };
            let Some(utilization) = obj
                .get("utilization")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite())
            else {
                continue;
            };
            let resets_at = obj
                .get("resets_at")
                .and_then(Value::as_str)
                .and_then(crate::util::normalize_rfc3339);
            windows.push(scoped_window(display_name, utilization, resets_at));
            if overage_included.is_none() {
                overage_included = Some(display_name.to_owned());
            }
        }
    }

    if let Some(spend_percent) = read_spend_percent(rate_limits) {
        windows.push(ProviderUsageWindow {
            id: "monthly_spend".to_owned(),
            kind: UsageWindowKind::Monthly,
            label: "Monthly spend".to_owned(),
            model_ids: None,
            used_percent: spend_percent,
            resets_at: None,
            window_duration_mins: None,
            exhausted: None,
            observed_at: None,
        });
    }

    sort_usage_windows(&mut windows);

    ClaudeUsageProbeOutcome::Snapshot {
        snapshot: ProviderUsageSnapshot {
            provider_instance_id,
            account_id: None,
            checked_at,
            windows,
            status: None,
            status_detail: None,
        },
        names: ClaudeScopedLimitNames { overage_included },
    }
}

fn usage_window_kind_order(kind: &UsageWindowKind) -> u8 {
    match kind {
        UsageWindowKind::Session => 0,
        UsageWindowKind::Weekly => 1,
        UsageWindowKind::Monthly => 2,
        _ => 3,
    }
}

/// Sort windows canonically (`Session < Weekly < Monthly < Other`, then `id`), matching GOAT v1
/// `sortWindows` (`packages/provider-core/src/server/usageLimits.ts:17-23`).
pub fn sort_usage_windows(windows: &mut [ProviderUsageWindow]) {
    windows.sort_by(|left, right| {
        usage_window_kind_order(&left.kind)
            .cmp(&usage_window_kind_order(&right.kind))
            .then_with(|| left.id.cmp(&right.id))
    });
}

/// Parse a streamed `rate_limit_event.rate_limit_info` object (`utilization` is `0.0..=1.0`,
/// multiplied by `100.0`; `resetsAt`/`resets_at` is epoch seconds or RFC 3339).
/// v1 `claudeRateLimitEventToUpdate` (`claudeUsageLimits.ts:154-166`).
pub fn claude_rate_limit_event_to_window(
    info: &Value,
    names: &ClaudeScopedLimitNames,
) -> Option<ProviderUsageWindow> {
    let rate_limit_type = info
        .get("rateLimitType")
        .or_else(|| info.get("rate_limit_type"))
        .and_then(Value::as_str)?;
    let utilization = info
        .get("utilization")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())?;
    let used_percent = utilization * 100.0;
    let resets_at = info
        .get("resetsAt")
        .or_else(|| info.get("resets_at"))
        .and_then(|value| match value {
            Value::Number(num) => {
                let secs = num.as_f64()?;
                (secs.is_finite() && secs > 0.0)
                    .then(|| crate::util::rfc3339_ms((secs * 1000.0).round() as i64))
            }
            Value::String(text) => crate::util::normalize_rfc3339(text),
            _ => None,
        });
    if let Some(window) = make_standard_window(rate_limit_type, used_percent, resets_at.clone()) {
        return Some(window);
    }
    if rate_limit_type == OVERAGE_INCLUDED_EVENT_TYPE
        && let Some(display_name) = names.overage_included.as_deref()
    {
        return Some(scoped_window(display_name, used_percent, resets_at));
    }
    None
}

/// Merge an updated window into a retained window list by `id`, preserving `resets_at` and
/// `window_duration_mins` when absent on the sparse update and maintaining canonical sort order
/// (v1 `applyUsageLimitsUpdate`, `packages/provider-core/src/server/usageLimits.ts:55-70`).
pub fn merge_usage_window(
    windows: &mut Vec<ProviderUsageWindow>,
    mut updated: ProviderUsageWindow,
) {
    updated.used_percent = clamp_percent(updated.used_percent);
    if let Some(existing) = windows.iter_mut().find(|w| w.id == updated.id) {
        if updated.resets_at.is_none() {
            updated.resets_at = existing.resets_at.clone();
        }
        if updated.window_duration_mins.is_none() {
            updated.window_duration_mins = existing.window_duration_mins;
        }
        *existing = updated;
    } else {
        windows.push(updated);
    }
    sort_usage_windows(windows);
}

/// v1 CLAUDE_AUTO_COMPACT_RESERVE_TOKENS: Claude compacts 33,000 tokens short of the window.
const AUTO_COMPACT_RESERVE_TOKENS: u64 = 33_000;
/// v1 MAX_REPORTED_MODELS.
const MAX_REPORTED_MODELS: usize = 128;

/// The last measurement of a turn: a message's usage or a bare token count (after compaction).
#[derive(Debug, Clone, PartialEq)]
pub enum UsageSample {
    Message(Value),
    Count(u64),
}

/// v1 optionalClaudeUsageTokenCount: a finite, non-negative number, rounded.
pub fn token_count(value: Option<&Value>) -> Option<u64> {
    let number = value?.as_f64()?;
    (number.is_finite() && number >= 0.0).then(|| number.round() as u64)
}

/// v1 claudeMessageInputTokens.
pub fn message_input_tokens(usage: &Value) -> u64 {
    [
        "input_tokens",
        "cache_creation_input_tokens",
        "cache_read_input_tokens",
    ]
    .iter()
    .map(|key| token_count(usage.get(*key)).unwrap_or(0))
    .sum()
}

/// v1 mergeClaudeStreamUsage: `message_delta` usage is per-message cumulative; absent or null
/// fields keep the `message_start` values.
pub fn merge_stream_usage(current: &Value, delta: &Value) -> Value {
    let mut merged = current.as_object().cloned().unwrap_or_default();
    if let Some(iterations) = delta.get("iterations").filter(|v| !v.is_null()) {
        merged.insert("iterations".into(), iterations.clone());
    }
    for (key, fallback) in [
        ("input_tokens", Value::from(0)),
        ("cache_creation_input_tokens", Value::Null),
        ("cache_read_input_tokens", Value::Null),
        ("output_tokens", Value::from(0)),
    ] {
        let value = token_count(delta.get(key))
            .or_else(|| token_count(current.get(key)))
            .map(Value::from)
            .unwrap_or(fallback);
        merged.insert(key.into(), value);
    }
    Value::Object(merged)
}

/// v1 claudeAutoCompactThreshold: a window at or above the model's context never applies.
pub fn auto_compact_threshold(window: Option<u64>, max_tokens: Option<u64>) -> Option<u64> {
    let window = window.filter(|w| *w > 0)?;
    if max_tokens.is_some_and(|max| window >= max) {
        return None;
    }
    window
        .checked_sub(AUTO_COMPACT_RESERVE_TOKENS)
        .filter(|threshold| *threshold > 0)
}

fn empty_snapshot(used_tokens: u64) -> ThreadTokenUsageSnapshot {
    ThreadTokenUsageSnapshot {
        used_tokens,
        total_processed_tokens: None,
        max_tokens: None,
        input_tokens: None,
        cached_input_tokens: None,
        output_tokens: None,
        reasoning_output_tokens: None,
        last_used_tokens: None,
        last_input_tokens: None,
        last_cached_input_tokens: None,
        last_output_tokens: None,
        last_reasoning_output_tokens: None,
        tool_uses: None,
        duration_ms: None,
        auto_compact_threshold: None,
        compacts_automatically: None,
        cost: None,
    }
}

/// v1 claudeProviderTurnTokenUsage, or the bare-count form of emitContextUsage. None for usage
/// without input (v1 skips `inputTokens <= 0`). The `last*` fields carry the same request's
/// numbers.
pub fn snapshot(
    sample: &UsageSample,
    max_tokens: Option<u64>,
    auto_compact_window: Option<u64>,
) -> Option<ThreadTokenUsageSnapshot> {
    let max_tokens = max_tokens.filter(|max| *max > 0);
    let threshold = auto_compact_threshold(auto_compact_window, max_tokens);
    match sample {
        UsageSample::Count(count) => {
            let mut snapshot = empty_snapshot(*count);
            snapshot.max_tokens = max_tokens;
            snapshot.auto_compact_threshold = threshold;
            Some(snapshot)
        }
        UsageSample::Message(usage) => {
            // After an advisor call the totals can count the same context twice; v1 takes the
            // last "message" iteration.
            let sample = usage
                .get("iterations")
                .and_then(Value::as_array)
                .and_then(|iterations| {
                    iterations
                        .iter()
                        .rev()
                        .find(|i| i.get("type").and_then(Value::as_str) == Some("message"))
                })
                .unwrap_or(usage);
            let input = message_input_tokens(sample);
            if input == 0 {
                return None;
            }
            let output = token_count(sample.get("output_tokens")).unwrap_or(0);
            let cached = token_count(sample.get("cache_read_input_tokens")).unwrap_or(0);
            let used = input.saturating_add(output);
            let mut snapshot = empty_snapshot(used);
            snapshot.max_tokens = max_tokens;
            snapshot.input_tokens = Some(input);
            snapshot.cached_input_tokens = Some(cached);
            snapshot.output_tokens = Some(output);
            snapshot.reasoning_output_tokens = Some(0);
            snapshot.last_used_tokens = Some(used);
            snapshot.last_input_tokens = Some(input);
            snapshot.last_cached_input_tokens = Some(cached);
            snapshot.last_output_tokens = Some(output);
            snapshot.last_reasoning_output_tokens = Some(0);
            snapshot.auto_compact_threshold = threshold;
            Some(snapshot)
        }
    }
}

/// Claude's `total_cost_usd` from a result, when it reports one.
pub fn result_cost(result: &Value) -> Option<TokenUsageCost> {
    let amount = result.get("total_cost_usd")?.as_f64()?;
    if !amount.is_finite() || amount < 0.0 {
        return None;
    }
    Some(TokenUsageCost {
        amount: serde_json::Number::from_f64(amount)?,
        currency: "USD".to_string(),
    })
}

/// v1 createClaudeReportedContext: context windows a result's `modelUsage` reported, per API
/// model id. Returns whether anything changed.
pub fn record_reported_windows(
    windows: &mut std::collections::HashMap<String, u64>,
    model_usage: Option<&Value>,
) -> bool {
    let Some(models) = model_usage.and_then(Value::as_object) else {
        return false;
    };
    let mut changed = false;
    for (model, entry) in models {
        if model.len() > 256 {
            continue;
        }
        let Some(window) = entry
            .get("contextWindow")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v >= 1.0)
            .map(|v| v.round() as u64)
        else {
            continue;
        };
        if windows.get(model) == Some(&window) {
            continue;
        }
        if !windows.contains_key(model) && windows.len() >= MAX_REPORTED_MODELS {
            continue;
        }
        windows.insert(model.clone(), window);
        changed = true;
    }
    changed
}

/// The context window the bundled catalog gives an API model id (v1
/// resolveClaudeCatalogContextWindowTokens). A model with a selectable window takes its `1m`
/// size only when the id carries the `[1m]` suffix; otherwise the window is left to what Claude
/// reports, since GOAT 2 passes the model id through without the catalog's suffixes.
pub fn catalog_context_window(api_model_id: &str) -> Option<u64> {
    let manifest: Value = serde_json::from_str(crate::probe::MANIFEST).ok()?;
    let trimmed = api_model_id.trim();
    let lower = trimmed.to_ascii_lowercase();
    let (base, one_million) = match lower.strip_suffix("[1m]") {
        Some(base) => (base.to_string(), true),
        None => (lower.clone(), false),
    };
    let stripped = crate::models::strip_claude_backend_decoration(&base);
    let stripped_no_date = crate::models::strip_date_suffix(&stripped);
    let model = manifest.get("models")?.as_array()?.iter().find(|model| {
        let matches = |candidate: &str| {
            model
                .get("slug")
                .and_then(Value::as_str)
                .is_some_and(|slug| slug.eq_ignore_ascii_case(candidate))
                || model
                    .get("aliases")
                    .and_then(Value::as_array)
                    .is_some_and(|aliases| {
                        aliases
                            .iter()
                            .filter_map(Value::as_str)
                            .any(|alias| alias.eq_ignore_ascii_case(candidate))
                    })
        };
        matches(&base)
            || (stripped != base && matches(&stripped))
            || (stripped_no_date != stripped && matches(stripped_no_date))
    })?;
    let profile = model.get("profile")?.as_str()?;
    let runtime = manifest.pointer(&format!("/profiles/{profile}/adapter/claudeCode"))?;
    if let Some(fixed) = runtime
        .get("fixedContextWindowTokens")
        .and_then(Value::as_u64)
    {
        return Some(fixed);
    }
    if one_million {
        return runtime
            .pointer("/contextWindowTokens/1m")
            .and_then(Value::as_u64);
    }
    None
}

fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.as_object()?.get(key)
}

fn settings_env(settings: &Value, key: &str) -> Option<String> {
    field(field(settings, "env")?, key)?
        .as_str()
        .map(str::to_owned)
}

/// v1 windowFrom: a per-model `modelSettings.<model>.autoCompactWindow` ("auto" clears it), else
/// the top-level `autoCompactWindow`, each an integer in 100,000..=1,000,000.
fn window_from(settings: &Value, model: &str) -> Option<Option<u64>> {
    let valid = |value: Option<&Value>| {
        value
            .and_then(Value::as_u64)
            .filter(|v| (100_000..=1_000_000).contains(v))
    };
    let model_window = field(settings, "modelSettings")
        .and_then(|m| field(m, model))
        .and_then(|m| field(m, "autoCompactWindow"));
    if model_window.and_then(Value::as_str) == Some("auto") {
        return Some(None);
    }
    valid(model_window)
        .or_else(|| valid(field(settings, "autoCompactWindow")))
        .map(Some)
}

/// Claude settings files, most specific first (v1 settingsFilesByPrecedence: local, project,
/// then the Claude home's user settings). v1 also looks for `settings.local.json` at the
/// repository root; GOAT 2 reads it from the working directory only.
pub fn settings_files(cwd: &str, config_dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    if !cwd.is_empty() {
        let dir = Path::new(cwd).join(".claude");
        files.push(dir.join("settings.local.json"));
        files.push(dir.join("settings.json"));
    }
    files.push(config_dir.join("settings.json"));
    files
}

/// v1 resolveAutoCompactWindow (`ClaudeCompactSettings.ts:39-91`): disabled compaction
/// (`autoCompactEnabled: false`, `DISABLE_COMPACT`, `DISABLE_AUTO_COMPACT`) gives None;
/// otherwise `CLAUDE_CODE_AUTO_COMPACT_WINDOW`, then the settings window (including the
/// `autoCompactWindow` provider setting folded into `launch_settings` and env by `launch.rs`).
/// Settings env beats the process env; launch settings beat the files.
pub fn resolve_auto_compact_window(
    model: &str,
    launch_settings: &Map<String, Value>,
    files: &[PathBuf],
    env: &dyn Fn(&str) -> Option<String>,
) -> Option<u64> {
    let model = {
        let lower = model.to_ascii_lowercase();
        if lower.ends_with("[1m]") {
            model[..model.len() - 4].to_string()
        } else {
            model.to_string()
        }
    };
    let names = [
        "DISABLE_COMPACT",
        "DISABLE_AUTO_COMPACT",
        "CLAUDE_CODE_AUTO_COMPACT_WINDOW",
    ];
    let launch = Value::Object(launch_settings.clone());
    let mut found: Vec<Option<String>> = names.iter().map(|n| settings_env(&launch, n)).collect();
    let mut enabled = field(&launch, "autoCompactEnabled").and_then(Value::as_bool);
    let mut window = window_from(&launch, &model);
    for file in files {
        if enabled.is_some() && window.is_some() && found.iter().all(Option::is_some) {
            break;
        }
        let Some(settings) = std::fs::read_to_string(file)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        else {
            continue;
        };
        for (slot, name) in found.iter_mut().zip(names) {
            if slot.is_none() {
                *slot = settings_env(&settings, name);
            }
        }
        if enabled.is_none() {
            enabled = field(&settings, "autoCompactEnabled").and_then(Value::as_bool);
        }
        if window.is_none() {
            window = window_from(&settings, &model);
        }
    }
    let lookup = |index: usize| found[index].clone().or_else(|| env(names[index]));
    let truthy = |value: Option<String>| {
        value.is_some_and(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
    };
    if enabled == Some(false) || truthy(lookup(0)) || truthy(lookup(1)) {
        return None;
    }
    if let Some(numeric) = lookup(2)
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|v| (100_000..=1_000_000).contains(v))
    {
        return Some(numeric);
    }
    window.flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn catalog_windows() {
        assert_eq!(catalog_context_window("claude-opus-5-5"), Some(1_000_000));
        assert_eq!(catalog_context_window("opus"), Some(1_000_000));
        assert_eq!(catalog_context_window("claude-haiku-4-5"), Some(200_000));
        assert_eq!(
            catalog_context_window("claude-sonnet-4-6[1m]"),
            Some(1_000_000)
        );
        assert_eq!(
            catalog_context_window("global.anthropic.claude-sonnet-4-6-20250514-v1:0[1m]"),
            Some(1_000_000)
        );
        assert_eq!(
            catalog_context_window("claude-haiku-4-5@20251001"),
            Some(200_000)
        );
        assert_eq!(catalog_context_window("claude-sonnet-4-6"), None);
        assert_eq!(catalog_context_window("not-a-model"), None);
    }

    #[test]
    fn threshold_needs_a_window_below_the_context() {
        assert_eq!(
            auto_compact_threshold(Some(150_000), Some(200_000)),
            Some(117_000)
        );
        assert_eq!(auto_compact_threshold(Some(200_000), Some(200_000)), None);
        assert_eq!(auto_compact_threshold(None, Some(200_000)), None);
        assert_eq!(auto_compact_threshold(Some(150_000), None), Some(117_000));
    }

    #[test]
    fn auto_compact_window_precedence() {
        let dir = std::env::temp_dir().join(format!("goat2-claude-usage-{}", crate::util::uuid()));
        let cwd = dir.join("project");
        let home = dir.join("home");
        std::fs::create_dir_all(cwd.join(".claude")).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let files = settings_files(cwd.to_str().unwrap(), &home);
        let write = |path: PathBuf, value: Value| std::fs::write(path, value.to_string()).unwrap();
        let launch = Map::new();
        let model = "claude-opus-4-5";

        write(
            home.join("settings.json"),
            serde_json::json!({"autoCompactWindow": 300_000}),
        );
        assert_eq!(
            resolve_auto_compact_window(model, &launch, &files, &no_env),
            Some(300_000)
        );

        write(
            cwd.join(".claude/settings.json"),
            serde_json::json!({"modelSettings": {model: {"autoCompactWindow": 250_000}}}),
        );
        assert_eq!(
            resolve_auto_compact_window(model, &launch, &files, &no_env),
            Some(250_000)
        );
        assert_eq!(
            resolve_auto_compact_window(&format!("{model}[1m]"), &launch, &files, &no_env),
            Some(250_000),
            "the [1m] suffix is not part of the model key"
        );

        write(
            cwd.join(".claude/settings.local.json"),
            serde_json::json!({"modelSettings": {model: {"autoCompactWindow": "auto"}}}),
        );
        assert_eq!(
            resolve_auto_compact_window(model, &launch, &files, &no_env),
            None
        );

        let env =
            |name: &str| (name == "CLAUDE_CODE_AUTO_COMPACT_WINDOW").then(|| "500000".to_string());
        assert_eq!(
            resolve_auto_compact_window(model, &launch, &files, &env),
            Some(500_000)
        );

        let mut settings_env = Map::new();
        settings_env.insert(
            "env".into(),
            serde_json::json!({"DISABLE_AUTO_COMPACT": "1"}),
        );
        assert_eq!(
            resolve_auto_compact_window(model, &settings_env, &files, &env),
            None
        );

        let mut disabled = Map::new();
        disabled.insert("autoCompactEnabled".into(), Value::Bool(false));
        assert_eq!(
            resolve_auto_compact_window(model, &disabled, &files, &env),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn placeholder_usage_is_skipped_and_iterations_pick_the_last_message() {
        assert!(
            snapshot(
                &UsageSample::Message(serde_json::json!({"output_tokens": 3})),
                None,
                None
            )
            .is_none()
        );
        let usage = serde_json::json!({
            "input_tokens": 9000, "output_tokens": 10,
            "iterations": [
                {"type": "message", "input_tokens": 100, "output_tokens": 5},
                {"type": "advisor", "input_tokens": 7000},
                {"type": "message", "input_tokens": 200, "cache_read_input_tokens": 50, "output_tokens": 7}
            ]
        });
        let snap = snapshot(&UsageSample::Message(usage), Some(200_000), None).unwrap();
        assert_eq!(snap.used_tokens, 257);
        assert_eq!(snap.cached_input_tokens, Some(50));
    }

    #[test]
    fn get_usage_response_maps_standard_scoped_and_spend_windows() {
        let checked_at = "2026-07-18T10:00:00.000Z".to_string();
        let response = serde_json::json!({
            "rate_limits_available": true,
            "rate_limits": {
                "five_hour": { "utilization": 54, "resets_at": "2026-07-18T14:39:00Z" },
                "seven_day": { "utilization": 18.4, "resets_at": "2026-07-24T08:59:00+00:00" },
                "model_scoped": [
                    { "display_name": "Ghost", "utilization": null, "resets_at": null },
                    { "display_name": "Fable Pro", "utilization": 73, "resets_at": "2026-07-24T08:59:00Z" }
                ],
                "spend": {
                    "enabled": true,
                    "used": { "amount_minor": 4631, "currency": "USD", "exponent": 2 },
                    "limit": { "amount_minor": 50000, "currency": "USD", "exponent": 2 }
                }
            }
        });
        let outcome = claude_usage_response_to_outcome(
            ProviderInstanceId::new("claudeAgent"),
            &response,
            checked_at.clone(),
        );
        let ClaudeUsageProbeOutcome::Snapshot { snapshot, names } = outcome else {
            panic!("expected snapshot");
        };
        assert_eq!(names.overage_included.as_deref(), Some("Fable Pro"));
        assert_eq!(snapshot.status, None);
        assert_eq!(snapshot.checked_at, checked_at);
        assert_eq!(snapshot.windows.len(), 4);

        assert_eq!(snapshot.windows[0].id, "five_hour");
        assert_eq!(snapshot.windows[0].kind, UsageWindowKind::Session);
        assert_eq!(snapshot.windows[0].label, "Session");
        assert_eq!(snapshot.windows[0].used_percent, 54.0);
        assert_eq!(snapshot.windows[0].window_duration_mins, Some(300));
        assert_eq!(
            snapshot.windows[0].resets_at.as_deref(),
            Some("2026-07-18T14:39:00.000Z")
        );

        assert_eq!(snapshot.windows[1].id, "seven_day");
        assert_eq!(snapshot.windows[1].kind, UsageWindowKind::Weekly);
        assert_eq!(snapshot.windows[1].used_percent, 18.4);
        assert_eq!(snapshot.windows[1].window_duration_mins, Some(10080));
        assert_eq!(
            snapshot.windows[1].resets_at.as_deref(),
            Some("2026-07-24T08:59:00.000Z")
        );

        assert_eq!(snapshot.windows[2].id, "seven_day_fable_pro");
        assert_eq!(snapshot.windows[2].kind, UsageWindowKind::Weekly);
        assert_eq!(snapshot.windows[2].label, "Weekly · Fable Pro");
        assert_eq!(snapshot.windows[2].used_percent, 73.0);

        assert_eq!(snapshot.windows[3].id, "monthly_spend");
        assert_eq!(snapshot.windows[3].kind, UsageWindowKind::Monthly);
        assert_eq!(snapshot.windows[3].label, "Monthly spend");
        assert!((snapshot.windows[3].used_percent - 9.262).abs() < 1e-6);

        // Unsupported and missing rate_limits cases.
        let unsupported = claude_usage_response_to_outcome(
            ProviderInstanceId::new("claudeAgent"),
            &serde_json::json!({ "rate_limits_available": false }),
            checked_at.clone(),
        );
        assert_eq!(unsupported, ClaudeUsageProbeOutcome::Unsupported);

        let missing = claude_usage_response_to_outcome(
            ProviderInstanceId::new("claudeAgent"),
            &serde_json::json!({ "rate_limits_available": true }),
            checked_at,
        );
        match missing {
            ClaudeUsageProbeOutcome::Snapshot { snapshot, .. } => {
                assert_eq!(snapshot.status, Some(ProviderUsageStatus::Unavailable));
                assert_eq!(
                    snapshot.status_detail.as_deref(),
                    Some("Claude usage response omitted rate limits")
                );
                assert!(snapshot.windows.is_empty());
            }
            _ => panic!("expected unavailable snapshot"),
        }
    }

    #[test]
    fn rate_limit_event_scales_fraction_and_merges_windows() {
        let no_names = ClaudeScopedLimitNames::default();
        let w_session = claude_rate_limit_event_to_window(
            &serde_json::json!({
                "status": "allowed",
                "rateLimitType": "five_hour",
                "utilization": 0.425,
                "resetsAt": 1784385540
            }),
            &no_names,
        )
        .expect("five_hour window");
        assert_eq!(w_session.id, "five_hour");
        assert_eq!(w_session.used_percent, 42.5);
        assert_eq!(w_session.window_duration_mins, Some(300));
        assert!(w_session.resets_at.as_deref().unwrap().ends_with('Z'));

        // Unnamed overage bucket is dropped until probed.
        assert!(
            claude_rate_limit_event_to_window(
                &serde_json::json!({
                    "rate_limit_type": "seven_day_overage_included",
                    "utilization": 0.6
                }),
                &no_names
            )
            .is_none()
        );

        let named = ClaudeScopedLimitNames {
            overage_included: Some("Sonnet".into()),
        };
        let w_overage = claude_rate_limit_event_to_window(
            &serde_json::json!({
                "rate_limit_type": "seven_day_overage_included",
                "utilization": 0.6
            }),
            &named,
        )
        .expect("named overage window");
        assert_eq!(w_overage.id, "seven_day_sonnet");
        assert_eq!(w_overage.label, "Weekly · Sonnet");
        assert_eq!(w_overage.used_percent, 60.0);

        let mut merged = Vec::new();
        merge_usage_window(&mut merged, w_session);
        merge_usage_window(&mut merged, w_overage);
        let w_session_updated = claude_rate_limit_event_to_window(
            &serde_json::json!({
                "rateLimitType": "five_hour",
                "utilization": 0.91
            }),
            &named,
        )
        .unwrap();
        assert_eq!(w_session_updated.resets_at, None);
        let original_resets_at = merged[0].resets_at.clone();
        assert!(original_resets_at.is_some());
        merge_usage_window(&mut merged, w_session_updated);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].id, "five_hour");
        assert_eq!(merged[0].used_percent, 91.0);
        assert_eq!(
            merged[0].resets_at, original_resets_at,
            "sparse rate_limit_event without resetsAt must preserve existing resets_at"
        );
        assert_eq!(merged[1].id, "seven_day_sonnet");

        // Canonical sort order: Session < Weekly (by id) < Monthly < Other.
        let mut out_of_order = Vec::new();
        merge_usage_window(
            &mut out_of_order,
            ProviderUsageWindow {
                id: "monthly_spend".into(),
                kind: UsageWindowKind::Monthly,
                label: "Monthly spend".into(),
                model_ids: None,
                used_percent: 10.0,
                resets_at: None,
                window_duration_mins: None,
                exhausted: None,
                observed_at: None,
            },
        );
        merge_usage_window(
            &mut out_of_order,
            ProviderUsageWindow {
                id: "seven_day_sonnet".into(),
                kind: UsageWindowKind::Weekly,
                label: "Weekly · Sonnet".into(),
                model_ids: None,
                used_percent: 20.0,
                resets_at: None,
                window_duration_mins: Some(WEEKLY_WINDOW_MINS),
                exhausted: None,
                observed_at: None,
            },
        );
        merge_usage_window(
            &mut out_of_order,
            ProviderUsageWindow {
                id: "seven_day".into(),
                kind: UsageWindowKind::Weekly,
                label: "Weekly".into(),
                model_ids: None,
                used_percent: 15.0,
                resets_at: None,
                window_duration_mins: Some(WEEKLY_WINDOW_MINS),
                exhausted: None,
                observed_at: None,
            },
        );
        merge_usage_window(
            &mut out_of_order,
            ProviderUsageWindow {
                id: "five_hour".into(),
                kind: UsageWindowKind::Session,
                label: "Session".into(),
                model_ids: None,
                used_percent: 5.0,
                resets_at: None,
                window_duration_mins: Some(SESSION_WINDOW_MINS),
                exhausted: None,
                observed_at: None,
            },
        );
        let ids: Vec<&str> = out_of_order.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "five_hour",
                "seven_day",
                "seven_day_sonnet",
                "monthly_spend"
            ]
        );
    }
}
