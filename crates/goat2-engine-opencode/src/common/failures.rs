//! Safe failure classification and timezone-safe reset timestamp parsing.
use chrono::{DateTime, SecondsFormat, Utc};
use goat2_engine_api::{is_schema_enforcement_failure, names_schema_enforcement_failure};
use regex::Regex;
use serde_json::Value;
use std::sync::OnceLock;

/// apps/engine-helper/src/failures.ts:10: recognized failure categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailureCategory {
    Auth,
    UsageLimit,
    Billing,
    ModelNotFound,
    /// The answer could not satisfy its output schema.
    SchemaEnforcement,
}
/// apps/engine-helper/src/failures.ts:53: fields used only for classification.
#[derive(Default)]
pub(crate) struct FailureSignal<'a> {
    pub status: Option<u16>,
    pub name: Option<&'a str>,
    pub kind: Option<&'a str>,
    pub text: Option<&'a str>,
}
/// The four classifiers; a pattern that does not compile (never, they are fixed) matches nothing.
fn patterns() -> &'static [Option<Regex>; 4] {
    static PATTERNS: OnceLock<[Option<Regex>; 4]> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        let p = [
            r"unauthori[sz]ed|unauthenticated|authenticat\w{0,6}:? +(?:required|failed)|not (?:signed|logged) in|(?:sign|log)[- ]?in (?:required|again)|invalid api key|incorrect api key|(?:api key|token|credentials?) (?:(?:has|have) )?(?:expired|been revoked)|expired (?:api key|token|credentials?)",
            r"(?:usage|request|monthly|team|account|plan) quota (?:exceeded|reached)|(?:account|team|plan|monthly|daily) usage limit|usage limit (?:for|on) (?:your|this) (?:account|team|plan)|usage limit (?:reached|exceeded)|plan limit|out of (?:usage|requests)|too many requests|rate limit(?:ed| exceeded| reached)?",
            r"(?:no|insufficient|not enough|out of)(?: usage)? credits?|credit balance|spend(?:ing)? limit|billing (?:issue|problem|required|error)|payment (?:required|failed|method)|upgrade (?:your|to a) plan",
            r"model(?: \S{1,120})? (?:not found|does not exist|is not available|not supported)|(?:unknown|no such) model|model not found",
        ];
        p.map(|p| Regex::new(&format!(r"(?i)(?:^|[\s,;:!?(])(?:{p})(?:$|[\s,;:!?)]|\.(?:\s|$))")).ok())
    })
}

/// Machine-readable rate-limit / usage-limit codes that may appear inside JSON bodies or quotes.
fn structured_usage_limit_code_pattern() -> &'static Option<Regex> {
    static PATTERN: OnceLock<Option<Regex>> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(
            r#"(?i)(?:^|[\s,;:!?("'{=\[])(?:account_rate_limit|free_tier_limit|rate_limit_exceeded|rate_limit_error|usage_limit_exceeded|usage_limit_reached)(?:$|[\s,;:!?)"'}=\]]|\.(?:\s|$))"#,
        )
        .ok()
    })
}

/// Strict full-string RFC-3339 timestamp with explicit UTC (`Z`) or numeric offset (`±HH:MM`).
fn explicit_reset_at_exact_pattern() -> &'static Option<Regex> {
    static PATTERN: OnceLock<Option<Regex>> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(
            r"^\d{4}-\d{2}-\d{2}[Tt ]\d{2}:\d{2}:\d{2}(?:\.\d{1,9})?(?:[Zz]|[+-]\d{2}:\d{2})$",
        )
        .ok()
    })
}

/// Embedded explicit UTC (`Z`) or numeric offset (`±HH:MM`) timestamp within bounded error text.
fn explicit_reset_at_embedded_pattern() -> &'static Option<Regex> {
    static PATTERN: OnceLock<Option<Regex>> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(
            r"(?:^|[^0-9A-Za-z])(\d{4}-\d{2}-\d{2}[Tt ]\d{2}:\d{2}:\d{2}(?:\.\d{1,9})?(?:[Zz]|[+-]\d{2}:\d{2}))(?:$|[^0-9A-Za-z])",
        )
        .ok()
    })
}

fn matches(pattern: &Option<Regex>, text: &str) -> bool {
    pattern.as_ref().is_some_and(|re| re.is_match(text))
}

fn bounded_prefix(text: &str) -> String {
    String::from_utf16_lossy(&text.encode_utf16().take(2000).collect::<Vec<_>>())
}

fn is_usage_limit_kind(kind: Option<&str>) -> bool {
    let Some(kind) = kind else {
        return false;
    };
    matches!(
        kind.trim().to_ascii_lowercase().as_str(),
        "provider.quota"
            | "provider.rate-limit"
            | "rate_limit"
            | "rate_limit_exceeded"
            | "rate_limit_error"
            | "account_rate_limit"
            | "free_tier_limit"
            | "usage_limit"
            | "usage_limit_exceeded"
            | "usage_limit_reached"
    )
}

/// Parse an explicit reset timestamp ONLY when an explicit UTC (`Z`) or numeric timezone offset
/// (`±HH:MM`) is present. Naive local timestamps and ambiguous wall-clock phrases are rejected.
pub(crate) fn parse_explicit_reset_at(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return None;
    }
    if !matches(explicit_reset_at_exact_pattern(), trimmed) {
        return None;
    }
    let normalized: String = trimmed
        .chars()
        .enumerate()
        .map(|(idx, ch)| match (idx, ch) {
            (10, ' ' | 't') => 'T',
            (_, 'z') => 'Z',
            _ => ch,
        })
        .collect();
    let parsed = DateTime::parse_from_rfc3339(&normalized).ok()?;
    Some(
        parsed
            .with_timezone(&Utc)
            .to_rfc3339_opts(SecondsFormat::Millis, true),
    )
}

/// Extract the first explicit UTC or numeric-offset timestamp from bounded error text.
pub(crate) fn extract_reset_at_from_text(text: &str) -> Option<String> {
    let bounded = bounded_prefix(text);
    let re = explicit_reset_at_embedded_pattern().as_ref()?;
    for captures in re.captures_iter(&bounded) {
        if let Some(candidate) = captures.get(1)
            && let Some(parsed) = parse_explicit_reset_at(candidate.as_str())
        {
            return Some(parsed);
        }
    }
    None
}

/// Extract an explicit UTC/offset reset timestamp from structured error/status payloads, falling
/// back to bounded message or response body text.
pub(crate) fn extract_reset_at_from_value(value: &Value) -> Option<String> {
    extract_reset_at_from_value_depth(value, 0)
}

fn extract_reset_at_from_value_depth(value: &Value, depth: u8) -> Option<String> {
    if depth > 3 {
        return None;
    }
    if let Some(text) = value.as_str() {
        return extract_reset_at_from_text(text);
    }
    let obj = value.as_object()?;
    for key in ["resetAt", "reset_at", "resetsAt", "resets_at"] {
        if let Some(raw) = obj.get(key).and_then(Value::as_str)
            && let Some(parsed) = parse_explicit_reset_at(raw)
        {
            return Some(parsed);
        }
    }
    for nested_key in ["data", "error", "status", "quota"] {
        if let Some(nested) = obj.get(nested_key)
            && nested.is_object()
            && let Some(parsed) = extract_reset_at_from_value_depth(nested, depth + 1)
        {
            return Some(parsed);
        }
    }
    for text_key in ["message", "responseBody", "body"] {
        if let Some(text) = obj.get(text_key).and_then(Value::as_str)
            && let Some(parsed) = extract_reset_at_from_text(text)
        {
            return Some(parsed);
        }
    }
    if let Some(body) = obj
        .get("response")
        .and_then(|resp| resp.get("body"))
        .and_then(Value::as_str)
        && let Some(parsed) = extract_reset_at_from_text(body)
    {
        return Some(parsed);
    }
    None
}

/// apps/engine-helper/src/failures.ts:53: classify bounded text without returning it.
pub(crate) fn failure_category(signal: &FailureSignal<'_>) -> Option<FailureCategory> {
    let text = bounded_prefix(signal.text.unwrap_or(""));
    let p = patterns();
    if signal.kind.is_some_and(is_schema_enforcement_failure) {
        return Some(FailureCategory::SchemaEnforcement);
    }
    if matches!(signal.status, Some(401 | 403))
        || matches!(
            signal.name,
            Some("ProviderAuthError" | "AuthenticationError")
        )
        || signal.kind == Some("provider.auth")
        || matches(&p[0], &text)
    {
        return Some(FailureCategory::Auth);
    }
    if signal.status == Some(402) || matches(&p[2], &text) {
        return Some(FailureCategory::Billing);
    }
    let claude = text
        .strip_prefix("You've hit your ")
        .and_then(|rest| rest.split(['\n', '·']).next())
        .is_some_and(|s| Regex::new(r"\blimit\b").is_ok_and(|re| re.is_match(s)));
    if signal.status == Some(429)
        || matches!(
            signal.name,
            Some(
                "RateLimitError"
                    | "UsageLimitError"
                    | "AccountRateLimitError"
                    | "FreeTierLimitError"
            )
        )
        || is_usage_limit_kind(signal.kind)
        || claude
        || matches(&p[1], &text)
        || matches(structured_usage_limit_code_pattern(), &text)
    {
        return Some(FailureCategory::UsageLimit);
    }
    if names_schema_enforcement_failure(&text) {
        return Some(FailureCategory::SchemaEnforcement);
    }
    if matches(&p[3], &text) {
        return Some(FailureCategory::ModelNotFound);
    }
    None
}
/// What a classified error says about the account behind it. A 403 without a known reason stays a 403: on
/// OpenCode Go it means the plan does not offer the model, and the host reads it so.
pub(crate) fn account_signal(
    category: Option<FailureCategory>,
    error: &Value,
    reset_at: Option<&str>,
) -> Option<goat2_engine_api::AccountSignal> {
    use goat2_engine_api::{AccountErrorCode, AccountSignal};
    let mut signal = AccountSignal::from_error(None, &[], Some(error), goat2_engine_api::now_ms())
        .unwrap_or_default();
    if signal.code.is_none() {
        match category? {
            FailureCategory::Auth => {
                signal.http_status.get_or_insert(401);
            }
            FailureCategory::Billing => signal.code = Some(AccountErrorCode::BillingRequired),
            FailureCategory::UsageLimit if signal.http_status != Some(429) => {
                signal.code = Some(AccountErrorCode::UsageLimit);
            }
            FailureCategory::UsageLimit => {}
            FailureCategory::ModelNotFound | FailureCategory::SchemaEnforcement => return None,
        }
    }
    Some(signal.with_reset_at(reset_at))
}

/// apps/engine-helper/src/failures.ts:67: fixed user-facing failure text.
pub(crate) fn safe_failure(
    engine: &str,
    category: FailureCategory,
) -> (String, &'static str, bool) {
    match category {
        FailureCategory::Auth => (
            format!("{engine} sign-in required: the provider rejected the credentials."),
            "provider_error",
            true,
        ),
        FailureCategory::UsageLimit => (
            format!("{engine} usage limit reached."),
            "usage_limit",
            false,
        ),
        FailureCategory::Billing => (
            format!("{engine} stopped: the provider account needs billing or credits."),
            "provider_error",
            false,
        ),
        FailureCategory::ModelNotFound => (
            format!("{engine} stopped: the selected model was not found."),
            "provider_error",
            false,
        ),
        FailureCategory::SchemaEnforcement => (
            goat2_engine_api::schema_failure_message(engine, false),
            super::step_end::SCHEMA_CLASS,
            false,
        ),
    }
}
