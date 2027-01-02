//! Shared rate-limit / quota classification and RFC 3339 `reset_at` extraction for ACP flavors.

use serde_json::Value;

use crate::flavor::PromptError;
use crate::stderr::sanitize_error_text;

const MAX_SCAN_BYTES: usize = 16 * 1024;
const MAX_JSON_DEPTH: usize = 8;
const MAX_JSON_NODES: usize = 64;
const MAX_TIMESTAMP_LEN: usize = 64;

#[path = "usage_limit_aside.rs"]
mod aside;
pub use aside::{
    ASIDE_AUTH_REQUIRED_CODE, ASIDE_RATE_LIMITED_CODE, classify_aside_prompt_auth_error,
    classify_aside_prompt_usage_limit,
};

/// True when `msg_lower` is explicitly framed as a tool, MCP server, plugin, or connector failure
/// rather than the model provider's own error.
pub(crate) fn is_explicit_mcp_or_tool_prefix(msg_lower: &str) -> bool {
    aside::is_explicit_mcp_or_tool_prefix(msg_lower)
}

const TIMESTAMP_JSON_KEYS: &[&str] = &[
    "resetAt",
    "reset_at",
    "resetsAt",
    "resets_at",
    "quotaResetTimeStamp",
    "quota_reset_timestamp",
    "quotaResetAt",
    "retryAfter",
    "retry_after",
];

const TIMESTAMP_TEXT_KEYS: &[&str] = &[
    "quotaresettimestamp",
    "quota_reset_timestamp",
    "quotaresetat",
    "reset_at",
    "resetat",
    "resets_at",
    "resetsat",
    "resets at",
    "reset at",
    "retry_after",
    "retryafter",
    "try again at",
    "try again after",
];

fn bounded_slice(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

pub(crate) fn collect_json_strings(
    value: &Value,
    depth: usize,
    budget: &mut usize,
    out: &mut Vec<String>,
) {
    if depth > MAX_JSON_DEPTH || *budget == 0 {
        return;
    }
    *budget -= 1;
    match value {
        Value::String(s) if !s.trim().is_empty() => {
            out.push(bounded_slice(s, 1024).to_owned());
        }
        Value::String(_) => {}
        Value::Array(items) => {
            for item in items {
                if *budget == 0 {
                    break;
                }
                collect_json_strings(item, depth + 1, budget, out);
            }
        }
        Value::Object(map) => {
            for v in map.values() {
                if *budget == 0 {
                    break;
                }
                collect_json_strings(v, depth + 1, budget, out);
            }
        }
        _ => {}
    }
}

/// Collect `error.message` (bounded to `MAX_SCAN_BYTES`) followed by up to `MAX_JSON_NODES`
/// non-empty strings from `error.data` (each bounded to 1024 bytes, depth capped at `MAX_JSON_DEPTH`).
pub(crate) fn collect_prompt_error_texts(error: &PromptError) -> Vec<String> {
    let mut texts = vec![bounded_slice(&error.message, MAX_SCAN_BYTES).to_owned()];
    if let Some(data) = error.data.as_ref() {
        let mut budget = MAX_JSON_NODES;
        collect_json_strings(data, 0, &mut budget, &mut texts);
    }
    texts
}

fn sanitize_and_validate_timestamp(raw: &str, extra_secrets: &[String]) -> Option<String> {
    let scrubbed = sanitize_error_text(raw, extra_secrets);
    let cleaned: String = scrubbed
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_TIMESTAMP_LEN)
        .collect();
    let trimmed = cleaned
        .trim()
        .trim_end_matches(['.', ',', ';', ')', ']', '}']);
    if trimmed.is_empty() || trimmed.contains("[redacted]") {
        return None;
    }
    // Preserve strict RFC 3339 syntax (full `:SS`, hour 00..=23, year >= 1970, explicit timezone):
    // `parse_rfc3339_ms` also accepts ISO-8601 `HH:MMZ`, `24:00:00`, and pre-epoch timestamps.
    let bytes = trimmed.as_bytes();
    if bytes.len() < 20
        || bytes.len() > 40
        || bytes.get(16) != Some(&b':')
        || bytes.get(11..13) == Some(b"24")
    {
        return None;
    }
    (goat2_engine_api::parse_rfc3339_ms(trimmed).is_some() && &bytes[..4] >= b"1970".as_slice())
        .then(|| trimmed.to_owned())
}

fn extract_timestamp_from_json(
    value: &Value,
    depth: usize,
    budget: &mut usize,
    extra_secrets: &[String],
) -> Option<String> {
    if depth > MAX_JSON_DEPTH || *budget == 0 {
        return None;
    }
    *budget -= 1;
    match value {
        Value::Object(map) => {
            for key in TIMESTAMP_JSON_KEYS {
                if let Some(s) = map.get(*key).and_then(Value::as_str)
                    && let Some(valid) = sanitize_and_validate_timestamp(s, extra_secrets)
                {
                    return Some(valid);
                }
            }
            for v in map.values() {
                if let Some(found) =
                    extract_timestamp_from_json(v, depth + 1, budget, extra_secrets)
                {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(items) => {
            for item in items {
                if let Some(found) =
                    extract_timestamp_from_json(item, depth + 1, budget, extra_secrets)
                {
                    return Some(found);
                }
            }
            None
        }
        Value::String(text) => extract_timestamp_from_text(text, extra_secrets),
        _ => None,
    }
}

fn extract_timestamp_from_text(text: &str, extra_secrets: &[String]) -> Option<String> {
    let bounded = bounded_slice(text, MAX_SCAN_BYTES);
    let lower = bounded.to_ascii_lowercase();
    for key in TIMESTAMP_TEXT_KEYS {
        let mut search_start = 0;
        while let Some(rel) = lower[search_start..].find(key) {
            let pos = search_start + rel;
            let after_key = &bounded[pos + key.len()..];
            let trimmed = after_key.trim_start_matches([' ', ':', '=', '"', '\'']);
            let end = trimmed
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, '"' | '\'' | ',' | '}' | ')' | ']')
                })
                .unwrap_or(trimmed.len());
            if let Some(valid) = sanitize_and_validate_timestamp(&trimmed[..end], extra_secrets) {
                return Some(valid);
            }
            search_start = pos + key.len();
        }
    }
    // Fallback: scan whitespace/punctuation-delimited tokens for a strict UTC/offset RFC 3339 timestamp.
    for token in bounded.split(|c: char| {
        c.is_whitespace() || matches!(c, '"' | '\'' | ',' | '{' | '}' | '(' | ')' | '[' | ']')
    }) {
        if token.len() >= 20
            && token.as_bytes().get(4) == Some(&b'-')
            && let Some(valid) = sanitize_and_validate_timestamp(token, extra_secrets)
        {
            return Some(valid);
        }
    }
    None
}

/// Extract an explicit UTC or offset RFC 3339 reset timestamp from `data` or `message`.
/// Rejects naive timestamps without an explicit timezone (`Z` or `±HH:MM`) and malformed dates.
pub fn extract_reset_at(
    message: &str,
    data: Option<&Value>,
    extra_secrets: &[String],
) -> Option<String> {
    if let Some(data) = data {
        let mut budget = MAX_JSON_NODES;
        if let Some(ts) = extract_timestamp_from_json(data, 0, &mut budget, extra_secrets) {
            return Some(ts);
        }
    }
    extract_timestamp_from_text(message, extra_secrets)
}

/// True when `code` or lowercased error text indicates a rate-limit or quota exhaustion error.
pub fn is_rate_limit_or_quota(code: i32, lower: &str) -> bool {
    if code == 429 || code == ACP_QUOTA_EXCEEDED_CODE {
        return true;
    }
    const MARKERS: &[&str] = &[
        "resource_exhausted",
        "quota_exhausted",
        "quota exhausted",
        "quota_exceeded",
        "quota exceeded",
        "quota reached",
        "model quota",
        "too many requests",
        "rate_limit",
        "ratelimit",
        "rate-limit",
        "usage_limit",
        "usage limit",
        "spending limit",
        "monthly limit",
        "billing limit",
        "plan limit",
        "credits exhausted",
        "insufficient credits",
        "out of credits",
        "fast request limit",
        "premium request limit",
        "quotaresettimestamp",
        "quota_reset_timestamp",
    ];
    if MARKERS.iter().any(|m| lower.contains(m))
        || goat2_engine_api::has_stated_http_status(lower, 429)
    {
        return true;
    }
    lower.contains("rate limit")
        && (lower.contains("exceed")
            || lower.contains("reach")
            || lower.contains("exhaust")
            || lower.contains("hit")
            || lower.contains("retry")
            || lower.contains("try again")
            || lower.contains("throttl"))
}

/// Format a consistent user-facing usage-limit message for `provider_name`.
pub fn format_usage_limit_message(provider_name: &str, reset_at: Option<&str>) -> String {
    match reset_at {
        Some(ts) => {
            format!("{provider_name} usage limit reached (resets at {ts}). Try again later.")
        }
        None => format!("{provider_name} usage limit reached. Try again later."),
    }
}

/// Resolve `(message, optional_reset_at)` for a `session/prompt` response carrying
/// `stopReason: "rate_limit"`.
pub fn resolve_rate_limit_stop(
    flavor: &dyn crate::flavor::AcpFlavor,
    response: &Value,
    extra_secrets: &[String],
) -> (String, Option<String>) {
    let synthetic = PromptError {
        code: 429,
        message: "rate_limit".into(),
        data: Some(response.clone()),
    };
    flavor
        .prompt_usage_limit(&synthetic, extra_secrets)
        .unwrap_or_else(|| {
            let reset_at = extract_reset_at("", Some(response), extra_secrets);
            let msg = format_usage_limit_message(flavor.driver(), reset_at.as_deref());
            (msg, reset_at)
        })
}

/// The JSON-RPC code of ACP's "authentication required".
const AUTH_REQUIRED_CODE: i32 = -32000;

/// Whether the agent's message is itself a refused sign-in: its first sentence says that and nothing else. A
/// message that only quotes one (a tool or an MCP server that was refused) is not.
pub(crate) fn states_refused_sign_in(message: &str) -> bool {
    let first = message
        .split(['.', ',', '\n'])
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    matches!(
        first.as_str(),
        "auth_required"
            | "authentication required"
            | "authentication failed"
            | "unauthenticated"
            | "unauthorized"
            | "not authenticated"
            | "not logged in"
            | "not signed in"
            | "login required"
            | "sign in required"
            | "invalid api key"
            | "invalid_api_key"
            | "token expired"
    )
}

/// What a `session/prompt` error says about the account. `auth`: the flavor read it as a refused sign-in
/// (some look for a word anywhere in the text, so the error must also be one by its code or its own words);
/// `usage_limit`: as a used-up limit, with the reset it found.
pub(crate) fn prompt_account_signal(
    driver: &str,
    error: &PromptError,
    auth: bool,
    usage_limit: Option<&(String, Option<String>)>,
    now_ms: i64,
) -> Option<goat2_engine_api::AccountSignal> {
    use goat2_engine_api::{AccountErrorCode, AccountSignal};
    // A refused or full model comes with the status of a used-up quota or a refused sign-in, and can repeat a
    // request that names any other condition. Only what the error says itself counts then.
    let own_words = (driver == "antigravity")
        .then(|| crate::agents::antigravity_recovery::service_failures::own_text(error))
        .flatten()
        .map(|message| PromptError {
            code: error.code,
            message,
            data: None,
        });
    let error = own_words.as_ref().unwrap_or(error);
    let status = u16::try_from(error.code)
        .ok()
        .filter(|s| (400..600).contains(s));
    let aside_ctx = if driver == "aside" {
        Some(aside::aside_signal_context(error)?)
    } else {
        None
    };
    if driver == "grok"
        && error.code != GROK_RATE_LIMIT_CODE
        && crate::agents::grok_auth::should_suppress_account_signal(error, usage_limit.is_some())
    {
        return None;
    }
    // Antigravity names 401 and 403 only in its text, and they pause it for a minute at most.
    let read_error = if driver == "antigravity" {
        AccountSignal::from_error_text
    } else {
        AccountSignal::from_error
    };
    // `aside-acp` only serializes `{kind}` in `error.data` (reset timestamps are parsed separately
    // by `extract_reset_at`). Skip walking nested `error.data` payloads like `toolOutput` and feed
    // only the cleaned effective Aside line into `AccountSignal::from_error` to prevent tool or
    // path-string quarantine.
    let signal_text = aside_ctx
        .as_ref()
        .map_or(error.message.as_str(), |ctx| ctx.cleaned.as_str());
    let signal_data = (driver != "aside").then_some(error.data.as_ref()).flatten();
    let mut read = read_error(status, &[signal_text], signal_data, now_ms);
    // The first condition in [AccountErrorCode]'s order wins, as among the shared markers.
    if driver == "antigravity"
        && let Some(code) = crate::agents::antigravity_recovery::account_error_code(error)
        && read
            .as_ref()
            .is_none_or(|s| s.code.is_none_or(|c| c as u8 > code as u8))
    {
        read.get_or_insert_default().code = Some(code);
    }
    // The host would pause the account for these, or move the thread to another one.
    if own_words.is_some()
        && read.as_ref().is_none_or(|s| {
            matches!(
                s.code,
                None | Some(AccountErrorCode::UsageLimit | AccountErrorCode::RateLimit)
            )
        })
    {
        return None;
    }
    let auth = auth && (error.code == AUTH_REQUIRED_CODE || states_refused_sign_in(&error.message));
    if let Some(ctx) = aside_ctx.as_ref() {
        if classify_aside_prompt_auth_error(error).is_some() {
            // Preserve stronger terminal account/auth codes (<= AccessRefused); otherwise a
            // confirmed Aside auth error supersedes weaker rate/usage limit signals.
            if let Some(existing) = read.as_ref()
                && existing
                    .code
                    .is_some_and(|c| c as u8 <= AccountErrorCode::AccessRefused as u8)
            {
                return read;
            }
            return Some(AccountSignal {
                http_status: Some(401),
                ..AccountSignal::default()
            });
        }
        let aside_code = if aside::is_aside_credits_depleted(ctx.kind, &ctx.cleaned) {
            Some(AccountErrorCode::CreditsDepleted)
        } else if aside::is_aside_billing_required(error, ctx.kind, &ctx.cleaned) {
            Some(AccountErrorCode::BillingRequired)
        } else if aside::is_aside_rate_limited(error, ctx.kind, &ctx.cleaned) {
            Some(AccountErrorCode::RateLimit)
        } else {
            None
        };
        if let Some(code) = aside_code
            && read
                .as_ref()
                .is_none_or(|s| s.code.is_none_or(|existing| existing as u8 > code as u8))
        {
            read.get_or_insert_default().code = Some(code);
        }
    }
    if error.code == ACP_QUOTA_EXCEEDED_CODE && read.as_ref().is_none_or(|s| s.code.is_none()) {
        let code = if driver == "grok" {
            AccountErrorCode::RateLimit
        } else {
            AccountErrorCode::UsageLimit
        };
        read.get_or_insert_default().code = Some(code);
    }
    if auth
        && read
            .as_ref()
            .is_none_or(|s| s.code.is_none() && s.http_status.is_none())
    {
        read.get_or_insert_default().http_status = Some(401);
    }
    let Some((_, reset_at)) = usage_limit else {
        if let Some(ctx) = aside_ctx.as_ref()
            && let Some(signal) = read
        {
            if signal.reset_at_ms.is_none() {
                let reset_at = extract_reset_at(&ctx.raw_tail, error.data.as_ref(), &[]);
                return Some(signal.with_reset_at(reset_at.as_deref()));
            }
            return Some(signal);
        }
        return read;
    };
    let mut signal = read.unwrap_or_default();
    if signal.code.is_none() && signal.http_status != Some(429) {
        signal.code = Some(AccountErrorCode::UsageLimit);
    }
    Some(signal.with_reset_at(reset_at.as_deref()))
}

/// The account signal of a prompt that ended on the provider's rate limit without an error to read.
pub(crate) fn rate_limited_event(reset_at: Option<&str>) -> goat2_engine_api::EngineEvent {
    use goat2_engine_api::{AccountErrorCode, AccountSignal, EngineEvent};
    EngineEvent::AccountSignal {
        signal: AccountSignal::of(AccountErrorCode::RateLimit).with_reset_at(reset_at),
    }
}

/// Standard ACP JSON-RPC error code for `QuotaExceeded` (`-32003`).
pub const ACP_QUOTA_EXCEEDED_CODE: i32 = -32003;

/// Alias for [`ACP_QUOTA_EXCEEDED_CODE`].
pub(crate) const GROK_RATE_LIMIT_CODE: i32 = ACP_QUOTA_EXCEEDED_CODE;

/// Classify a `session/prompt` JSON-RPC error as a quota/rate-limit failure, returning
/// `(user_message, optional_rfc3339_reset_at)` for `EngineEvent::UsageLimited`.
pub fn classify_prompt_usage_limit(
    provider_name: &str,
    error: &PromptError,
    extra_secrets: &[String],
) -> Option<(String, Option<String>)> {
    let safe_msg =
        sanitize_error_text(bounded_slice(&error.message, MAX_SCAN_BYTES), extra_secrets);
    if error.code != 429
        && error.code != ACP_QUOTA_EXCEEDED_CODE
        && is_explicit_mcp_or_tool_prefix(&safe_msg.to_ascii_lowercase())
    {
        return None;
    }
    let texts = collect_prompt_error_texts(error);
    let combined = if texts.len() <= 1 {
        safe_msg
    } else {
        let joined = sanitize_error_text(
            bounded_slice(&texts[1..].join(" "), MAX_SCAN_BYTES),
            extra_secrets,
        );
        format!("{safe_msg} {joined}")
    };
    let lower = combined.to_ascii_lowercase();
    if !is_rate_limit_or_quota(error.code, &lower) {
        return None;
    }
    let reset_at = extract_reset_at(&error.message, error.data.as_ref(), extra_secrets);
    let message = format_usage_limit_message(provider_name, reset_at.as_deref());
    Some((message, reset_at))
}

#[cfg(test)]
#[path = "usage_limit_tests.rs"]
mod tests;
