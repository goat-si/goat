//! Shared rate-limit / quota classification and RFC 3339 `reset_at` extraction for ACP flavors.

use serde_json::Value;

use crate::agents::antigravity_recovery::is_valid_rfc3339_timestamp;
use crate::flavor::PromptError;
use crate::stderr::sanitize_error_text;

const MAX_SCAN_BYTES: usize = 16 * 1024;
const MAX_JSON_DEPTH: usize = 8;
const MAX_JSON_NODES: usize = 64;
const MAX_TIMESTAMP_LEN: usize = 64;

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
    is_valid_rfc3339_timestamp(trimmed).then(|| trimmed.to_owned())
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

fn has_http_429_marker(lower: &str) -> bool {
    const MARKERS: &[&str] = &[
        "http 429",
        "http/1.1 429",
        "http/2 429",
        "status 429",
        "status: 429",
        "status=429",
        "statuscode 429",
        "statuscode: 429",
        "status_code 429",
        "status_code: 429",
        "code 429",
        "code: 429",
        "code=429",
        "error 429",
        "429 too many",
        "429 resource_exhausted",
        "429 rate",
    ];
    MARKERS.iter().any(|m| lower.contains(m))
}

/// True when `code` or lowercased error text indicates a rate-limit or quota exhaustion error.
pub fn is_rate_limit_or_quota(code: i32, lower: &str) -> bool {
    if code == 429 {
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
    if MARKERS.iter().any(|m| lower.contains(m)) || has_http_429_marker(lower) {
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

/// Aside `aside-acp` JSON-RPC code for authentication required (`goat2-aside-acp::errors::ERR_AUTH_REQUIRED`).
pub const ASIDE_AUTH_REQUIRED_CODE: i32 = -32000;

/// Aside `aside-acp` JSON-RPC code for rate/credit exhaustion (`goat2-aside-acp::errors::ERR_RATE_LIMITED`).
pub const ASIDE_RATE_LIMITED_CODE: i32 = -32002;

fn aside_error_kind(data: Option<&Value>) -> Option<&str> {
    data.and_then(|v| v.get("kind")).and_then(Value::as_str)
}

fn normalized_aside_message(error: &PromptError, extra_secrets: &[String]) -> String {
    sanitize_error_text(bounded_slice(&error.message, MAX_SCAN_BYTES), extra_secrets)
        .to_ascii_lowercase()
        .replace('\u{2019}', "'")
}

fn is_aside_browser_closed(kind: Option<&str>, msg_lower: &str) -> bool {
    kind == Some("browser_closed")
        || msg_lower.contains("aside isn't running")
        || msg_lower.contains("aside is not running")
        || msg_lower.contains("aside browser isn't running")
        || msg_lower.contains("aside browser is not running")
        || msg_lower.contains("aside is closed")
        || msg_lower.contains("aside browser is closed")
}

fn is_aside_non_account_kind(kind: Option<&str>) -> bool {
    matches!(
        kind,
        Some("invalid_selection" | "aside_offline" | "cancelled")
    )
}

fn strip_cli_error_prefix(mut line: &str) -> &str {
    loop {
        let trimmed = line.trim();
        if let Some(rest) = trimmed
            .strip_prefix("• error:")
            .or_else(|| trimmed.strip_prefix("• error "))
            .or_else(|| trimmed.strip_prefix("error:"))
        {
            line = rest;
        } else {
            return trimmed;
        }
    }
}

fn strip_error_wrapper_prefix(mut line: &str) -> &str {
    loop {
        let trimmed = strip_cli_error_prefix(line);
        if let Some(rest) = trimmed.strip_prefix("internal error:") {
            line = rest;
        } else {
            return trimmed;
        }
    }
}

/// True when `msg_lower` (from `error.message` only, never `error.data`) is explicitly framed as
/// a tool, MCP server, plugin, or connector failure rather than the model provider's own error.
fn is_tool_failure_prefix(msg_lower: &str) -> bool {
    let trimmed = strip_error_wrapper_prefix(msg_lower);
    if trimmed.starts_with("mcp ")
        || trimmed.starts_with("mcp_")
        || trimmed.starts_with("mcp-")
        || trimmed.starts_with("mcperror")
        || trimmed.starts_with("tool ")
        || trimmed.starts_with("tool_")
        || trimmed.starts_with("tool-")
        || trimmed.starts_with("toolerror")
        || trimmed.starts_with("tooloutput")
        || trimmed.starts_with("toolresult")
        || trimmed.starts_with("plugin ")
        || trimmed.starts_with("plugin_")
        || trimmed.starts_with("plugin-")
        || trimmed.starts_with("connector ")
        || trimmed.starts_with("connector_")
        || trimmed.starts_with("connector-")
    {
        return true;
    }
    if let Some((prefix, _)) = trimmed.split_once(':') {
        let subject = prefix.trim();
        if (subject.ends_with(" failed") || subject.contains(" failed to "))
            && !subject.contains("aside")
            && !subject.contains("grok")
            && !subject.contains("antigravity")
        {
            return true;
        }
    }
    false
}

fn is_non_account_aside_line(line: &str) -> bool {
    let trimmed = strip_error_wrapper_prefix(line);
    if is_tool_failure_prefix(trimmed) {
        return true;
    }
    if trimmed.contains("enospc")
        || trimmed.contains("disk quota")
        || trimmed.contains("filesystem quota")
        || trimmed.contains("no space left on device")
    {
        return true;
    }
    if trimmed.starts_with("open ")
        || trimmed.starts_with("stat ")
        || trimmed.starts_with("read ")
        || trimmed.starts_with("write ")
        || trimmed.starts_with("failed reading ")
        || trimmed.starts_with("failed opening ")
        || trimmed.starts_with("resource not found")
        || trimmed.starts_with("file not found")
    {
        return true;
    }
    if let Some((prefix, _)) = trimmed.split_once(':')
        && matches!(
            prefix.trim(),
            "enospc" | "enoent" | "eacces" | "eperm" | "resource not found" | "file not found"
        )
    {
        return true;
    }
    false
}

fn is_path_or_uri_token(raw_token: &str) -> bool {
    let token = raw_token.trim_matches(|c: char| {
        matches!(
            c,
            '"' | '\'' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | ',' | ';' | ':' | '.'
        )
    });
    if token.is_empty() {
        return false;
    }
    if token.contains("://") {
        return true;
    }
    if token.contains('/') || token.contains('\\') {
        if token.starts_with("http/") {
            return false;
        }
        let slash_count = token.bytes().filter(|&b| b == b'/' || b == b'\\').count();
        let has_ext = token
            .rsplit(['/', '\\'])
            .next()
            .is_some_and(|seg| seg.contains('.'));
        if token.starts_with(['/', '.', '~'])
            || slash_count >= 2
            || has_ext
            || token.as_bytes().get(1) == Some(&b':')
        {
            return true;
        }
    }
    const FILE_EXTS: &[&str] = &[
        ".rs", ".ts", ".tsx", ".js", ".jsx", ".py", ".go", ".md", ".json", ".toml", ".yaml",
        ".yml", ".txt", ".log", ".lock", ".sh", ".c", ".h", ".cpp", ".java", ".swift", ".kt",
    ];
    FILE_EXTS
        .iter()
        .any(|ext| token.len() > ext.len() && token.ends_with(ext))
}

/// Drops URI, filesystem path, and source-filename tokens so paths like `file:///repo/src/rate_limit.rs`
/// or `/tmp/build-14291/out` never trigger rate-limit or status-code substring heuristics.
fn strip_paths_and_uris(line: &str) -> String {
    line.split_whitespace()
        .filter(|tok| !is_path_or_uri_token(tok))
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_trailing_reset_detail_line(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with("resets at")
        || trimmed.starts_with("reset at")
        || trimmed.starts_with("resets in")
        || trimmed.starts_with("retry after")
        || trimmed.starts_with("try again at")
        || trimmed.starts_with("try again after")
        || trimmed.starts_with("try again in")
        || trimmed.starts_with("try again later")
}

/// Selects the final substantive error line from an Aside message (because `aside-acp` CLI joins
/// earlier stderr `Error:` lines with `\n`, leaving the terminal exit error last) and rejects lines
/// attributed to tools, MCP servers, connectors, plugins, or OS filesystem failures.
fn effective_aside_line(msg_lower: &str) -> Option<&str> {
    let lines: Vec<&str> = msg_lower
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return Some("");
    }
    let mut idx = lines.len() - 1;
    while idx > 0 && is_trailing_reset_detail_line(lines[idx]) {
        idx -= 1;
    }
    let line = lines[idx];
    if is_non_account_aside_line(line) {
        return None;
    }
    Some(strip_cli_error_prefix(line))
}

fn first_sentence_lower(msg_lower: &str) -> &str {
    msg_lower
        .split(['.', ',', '\n'])
        .next()
        .unwrap_or_default()
        .trim()
}

/// Extracts an external connected provider slug from messages like
/// `"The openai-codex sign-in has expired."`, returning `None` for Aside's own sign-in.
fn aside_connected_provider_auth_expired(cleaned_line: &str) -> Option<&str> {
    let idx = cleaned_line.find(" sign-in has expired")?;
    let before = cleaned_line[..idx].trim();
    let provider = before.strip_prefix("the ").unwrap_or(before).trim();
    if provider.is_empty()
        || provider.len() > 48
        || matches!(
            provider,
            "aside" | "your" | "this" | "my" | "account" | "user"
        )
        || !provider.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.')
        })
    {
        return None;
    }
    Some(provider)
}

fn is_aside_signed_out_message(cleaned_line: &str) -> bool {
    matches!(
        first_sentence_lower(cleaned_line),
        "sign in first" | "not signed in" | "signed out"
    ) || cleaned_line.contains("signed out of aside")
        || cleaned_line.contains("aside login")
}

fn is_aside_auth_message_line(raw_line: &str, cleaned_line: &str) -> bool {
    states_refused_sign_in(raw_line)
        || is_aside_signed_out_message(cleaned_line)
        || cleaned_line.contains("sign-in has expired")
        || cleaned_line.contains("auth-expired")
        || (cleaned_line.contains("aside remote control token")
            && (cleaned_line.contains("invalid")
                || cleaned_line.contains("expired")
                || cleaned_line.contains("rejected")
                || cleaned_line.contains("revoked")
                || cleaned_line.contains("unauthorized")
                || cleaned_line.contains("missing")
                || cleaned_line.contains("denied")))
        || cleaned_line.contains("invalid aside api token")
}

fn has_aside_auth_wording(raw_line: &str, cleaned_line: &str) -> bool {
    is_aside_auth_message_line(raw_line, cleaned_line)
        || cleaned_line.contains("account not found")
        || cleaned_line.contains("sign in")
        || cleaned_line.contains("sign-in")
        || cleaned_line.contains("signed out")
        || cleaned_line.contains("auth")
        || cleaned_line.contains("unauthorized")
        || cleaned_line.contains("token")
        || cleaned_line.contains("login")
        || cleaned_line.contains("logged in")
        || cleaned_line.contains("401")
}

fn is_aside_billing_required(error: &PromptError, kind: Option<&str>, cleaned_line: &str) -> bool {
    if error.code == 402 {
        return true;
    }
    let billing_text = cleaned_line.contains("payment_required")
        || cleaned_line.contains("payment required")
        || cleaned_line.contains("pro plan required")
        || cleaned_line.contains("upgrade to pro");
    if !billing_text {
        return false;
    }
    matches!(kind, Some("remote_unavailable" | "rate_limited"))
        || cleaned_line.starts_with("payment_required")
        || cleaned_line.starts_with("payment required")
        || cleaned_line.starts_with("pro plan required")
}

fn is_aside_credits_depleted(kind: Option<&str>, cleaned_line: &str) -> bool {
    if cleaned_line.contains("credit limit")
        || cleaned_line.contains("insufficient-credits")
        || cleaned_line.contains("insufficient credits")
        || cleaned_line.contains("out of credits")
        || cleaned_line.contains("credits exhausted")
        || cleaned_line.contains("fast mode requires usage credits")
    {
        return true;
    }
    cleaned_line.contains("weekly credits")
        && (kind == Some("rate_limited")
            || cleaned_line.contains("exhaust")
            || cleaned_line.contains("exceed")
            || cleaned_line.contains("limit")
            || cleaned_line.contains("out of")
            || cleaned_line.contains("deplet")
            || cleaned_line.contains("reach")
            || cleaned_line.contains("insufficient")
            || cleaned_line.contains("used up")
            || cleaned_line.contains("no weekly credits"))
}

fn is_aside_rate_limit_text(cleaned_line: &str) -> bool {
    cleaned_line.contains("too_many_requests") || is_rate_limit_or_quota(0, cleaned_line)
}

fn has_aside_rate_limit_hint(cleaned_line: &str) -> bool {
    is_aside_rate_limit_text(cleaned_line)
        || is_aside_credits_depleted(None, cleaned_line)
        || cleaned_line.contains("slow down")
        || cleaned_line.contains("throttl")
        || cleaned_line.contains("try again later")
        || cleaned_line.contains("rate limit")
        || cleaned_line.contains("too many")
        || cleaned_line.contains("quota")
        || cleaned_line.contains("weekly credits")
}

/// Aside shares JSON-RPC code `-32002` with ACP's resource-not-found code, and `aside-acp` derives
/// `kind == "rate_limited"` from raw error text, so require matching rate-limit/throttle wording
/// (or empty text) alongside `kind == "rate_limited"` or `-32002`.
fn is_aside_rate_limited(error: &PromptError, kind: Option<&str>, cleaned_line: &str) -> bool {
    (kind == Some("rate_limited")
        && (cleaned_line.is_empty() || has_aside_rate_limit_hint(cleaned_line)))
        || cleaned_line.contains("too_many_requests")
        || (error.code == ASIDE_RATE_LIMITED_CODE && is_rate_limit_or_quota(0, cleaned_line))
}

/// Classify an Aside `session/prompt` JSON-RPC error as an authentication/sign-in failure,
/// returning a secret-free user-facing prompt for `EngineEvent::AuthRequired`.
///
/// Recognizes `goat2-aside-acp`'s `ERR_AUTH_REQUIRED` (`-32000`, `data.kind = "signed_out" | "auth_required"`),
/// HTTP `401`, Aside-specific sign-in expiry phrasing, connected-provider expiry (preserving the
/// provider slug without closing the Aside account), and `-32002` when paired with explicit
/// signed-out/auth-expired text (never misclassifying `browser_closed`, `-32002` rate limits,
/// or a tool/MCP/connector refusal).
pub fn classify_aside_prompt_auth_error(error: &PromptError) -> Option<String> {
    let kind = aside_error_kind(error.data.as_ref());
    let msg_lower = normalized_aside_message(error, &[]);
    if is_aside_browser_closed(kind, &msg_lower)
        || is_aside_non_account_kind(kind)
        || kind == Some("rate_limited")
    {
        return None;
    }
    let effective = effective_aside_line(&msg_lower)?;
    let cleaned = strip_paths_and_uris(effective);
    if let Some(provider) = aside_connected_provider_auth_expired(&cleaned) {
        return Some(format!(
            "The {provider} sign-in connected in Aside has expired. Reconnect {provider} in Aside settings, then try again."
        ));
    }
    const SIGNED_OUT_MSG: &str =
        "Aside is signed out. Sign in inside Aside or run `aside login`, then try again.";
    const AUTH_EXPIRED_MSG: &str = "Aside authentication expired or was rejected. Sign in again in Aside or check your Remote Control token.";
    let auth_confirmed = cleaned.is_empty() || has_aside_auth_wording(effective, &cleaned);
    if kind == Some("signed_out") {
        return auth_confirmed.then(|| SIGNED_OUT_MSG.to_owned());
    }
    if kind == Some("auth_required") {
        return auth_confirmed.then(|| AUTH_EXPIRED_MSG.to_owned());
    }
    if error.code == ASIDE_AUTH_REQUIRED_CODE || error.code == 401 {
        if !auth_confirmed {
            return None;
        }
        return Some(if is_aside_signed_out_message(&cleaned) {
            SIGNED_OUT_MSG.to_owned()
        } else {
            AUTH_EXPIRED_MSG.to_owned()
        });
    }
    if error.code == ASIDE_RATE_LIMITED_CODE {
        if is_aside_auth_message_line(effective, &cleaned)
            && !is_aside_rate_limit_text(&cleaned)
            && !is_aside_credits_depleted(kind, &cleaned)
            && !is_aside_billing_required(error, kind, &cleaned)
        {
            return Some(if is_aside_signed_out_message(&cleaned) {
                SIGNED_OUT_MSG.to_owned()
            } else {
                AUTH_EXPIRED_MSG.to_owned()
            });
        }
        return None;
    }
    if is_aside_auth_message_line(effective, &cleaned) {
        return Some(if is_aside_signed_out_message(&cleaned) {
            SIGNED_OUT_MSG.to_owned()
        } else {
            AUTH_EXPIRED_MSG.to_owned()
        });
    }
    None
}

/// Classify an Aside `session/prompt` JSON-RPC error as a quota, credit, billing, or rate-limit
/// failure, returning `(user_message, optional_rfc3339_reset_at)` for `EngineEvent::UsageLimited`.
pub fn classify_aside_prompt_usage_limit(
    error: &PromptError,
    extra_secrets: &[String],
) -> Option<(String, Option<String>)> {
    if classify_aside_prompt_auth_error(error).is_some() {
        return None;
    }
    let kind = aside_error_kind(error.data.as_ref());
    let msg_lower = normalized_aside_message(error, extra_secrets);
    if is_aside_browser_closed(kind, &msg_lower) || is_aside_non_account_kind(kind) {
        return None;
    }
    let effective = effective_aside_line(&msg_lower)?;
    let cleaned = strip_paths_and_uris(effective);
    // Check depleted credits before billing upsells so a weekly-credit limit mentioning
    // "Upgrade to Pro" stays a temporary usage limit with its reset timestamp intact.
    if is_aside_credits_depleted(kind, &cleaned) {
        let reset_at = extract_reset_at(&error.message, error.data.as_ref(), extra_secrets);
        let message = format_usage_limit_message("Aside", reset_at.as_deref());
        return Some((message, reset_at));
    }
    if is_aside_billing_required(error, kind, &cleaned) {
        return Some((
            "Aside plan or billing upgrade required. Check your Aside subscription and credits."
                .to_owned(),
            None,
        ));
    }
    let is_limit = is_aside_rate_limited(error, kind, &cleaned)
        || is_rate_limit_or_quota(error.code, &cleaned);
    if !is_limit {
        return None;
    }
    let reset_at = extract_reset_at(&error.message, error.data.as_ref(), extra_secrets);
    let message = format_usage_limit_message("Aside", reset_at.as_deref());
    Some((message, reset_at))
}

/// Whether the agent's message is itself a refused sign-in: its first sentence says that and nothing else. A
/// message that only quotes one (a tool or an MCP server that was refused) is not.
fn states_refused_sign_in(message: &str) -> bool {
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
        let kind = aside_error_kind(error.data.as_ref());
        let msg_lower = normalized_aside_message(error, &[]);
        if is_aside_browser_closed(kind, &msg_lower) || is_aside_non_account_kind(kind) {
            return None;
        }
        let effective = effective_aside_line(&msg_lower)?;
        let cleaned = strip_paths_and_uris(effective);
        // A connected provider's expired sign-in should surface AuthRequired naming that provider,
        // never quarantine the whole Aside account.
        if aside_connected_provider_auth_expired(&cleaned).is_some() {
            return None;
        }
        Some((kind, cleaned))
    } else {
        None
    };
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
        .map_or(error.message.as_str(), |(_, cleaned)| cleaned.as_str());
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
    if let Some((kind, cleaned)) = aside_ctx.as_ref() {
        let kind = *kind;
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
        let aside_code = if is_aside_credits_depleted(kind, cleaned) {
            Some(AccountErrorCode::CreditsDepleted)
        } else if is_aside_billing_required(error, kind, cleaned) {
            Some(AccountErrorCode::BillingRequired)
        } else if is_aside_rate_limited(error, kind, cleaned) {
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
    if driver == "grok"
        && error.code == GROK_RATE_LIMIT_CODE
        && read.as_ref().is_none_or(|s| s.code.is_none())
    {
        read.get_or_insert_default().code = Some(AccountErrorCode::RateLimit);
    }
    if auth
        && read
            .as_ref()
            .is_none_or(|s| s.code.is_none() && s.http_status.is_none())
    {
        read.get_or_insert_default().http_status = Some(401);
    }
    let Some((_, reset_at)) = usage_limit else {
        if driver == "aside"
            && let Some(signal) = read
        {
            if signal.reset_at_ms.is_none() {
                let reset_at = extract_reset_at(&error.message, error.data.as_ref(), &[]);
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

/// The JSON-RPC code Grok answers a rate-limited prompt with.
pub(crate) const GROK_RATE_LIMIT_CODE: i32 = -32003;

/// Classify a `session/prompt` JSON-RPC error as a quota/rate-limit failure, returning
/// `(user_message, optional_rfc3339_reset_at)` for `EngineEvent::UsageLimited`.
pub fn classify_prompt_usage_limit(
    provider_name: &str,
    error: &PromptError,
    extra_secrets: &[String],
) -> Option<(String, Option<String>)> {
    let safe_msg =
        sanitize_error_text(bounded_slice(&error.message, MAX_SCAN_BYTES), extra_secrets);
    if error.code != 429 && is_tool_failure_prefix(&safe_msg.to_ascii_lowercase()) {
        return None;
    }
    let mut data_strings = Vec::new();
    if let Some(data) = error.data.as_ref() {
        let mut budget = MAX_JSON_NODES;
        collect_json_strings(data, 0, &mut budget, &mut data_strings);
    }
    let combined = if data_strings.is_empty() {
        safe_msg
    } else {
        let joined = sanitize_error_text(
            bounded_slice(&data_strings.join(" "), MAX_SCAN_BYTES),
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
