//! Aside-specific (`aside-acp`) prompt authentication, quota/credit, billing, and account-signal
//! classification helpers.

use serde_json::Value;

use super::{
    MAX_SCAN_BYTES, bounded_slice, extract_reset_at, format_usage_limit_message,
    is_rate_limit_or_quota, states_refused_sign_in,
};
use crate::flavor::PromptError;
use crate::stderr::sanitize_error_text;

/// Aside `aside-acp` JSON-RPC code for authentication required (`goat2-aside-acp::errors::ERR_AUTH_REQUIRED`).
pub const ASIDE_AUTH_REQUIRED_CODE: i32 = -32000;

/// Aside `aside-acp` JSON-RPC code for rate/credit exhaustion (`goat2-aside-acp::errors::ERR_RATE_LIMITED`).
pub const ASIDE_RATE_LIMITED_CODE: i32 = -32002;

pub(super) struct AsideSignalContext<'a> {
    pub kind: Option<&'a str>,
    pub cleaned: String,
    pub raw_tail: String,
}

struct AsideEffectiveSegment {
    raw_line: String,
    effective_lower: String,
    cleaned_lower: String,
    raw_tail: String,
}

pub(super) fn aside_error_kind(data: Option<&Value>) -> Option<&str> {
    data.and_then(|v| v.get("kind")).and_then(Value::as_str)
}

fn sanitize_aside_message(error: &PromptError, extra_secrets: &[String]) -> String {
    sanitize_error_text(bounded_slice(&error.message, MAX_SCAN_BYTES), extra_secrets)
}

fn normalize_line(line: &str) -> String {
    line.to_ascii_lowercase().replace('\u{2019}', "'")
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

fn strip_cli_error_prefix_preserving_case(mut line: &str) -> &str {
    loop {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        let strip_len = if lower.starts_with("• error:") {
            "• error:".len()
        } else if lower.starts_with("• error ") {
            "• error ".len()
        } else if lower.starts_with("error:") {
            "error:".len()
        } else {
            return trimmed;
        };
        line = &trimmed[strip_len..];
    }
}

fn strip_error_wrapper_prefix(mut line: &str) -> &str {
    loop {
        let trimmed = strip_cli_error_prefix_preserving_case(line);
        if let Some(rest) = trimmed.strip_prefix("internal error:") {
            line = rest;
        } else {
            return trimmed;
        }
    }
}

/// True when `msg_lower` (from `error.message` only, never `error.data`) is explicitly framed as
/// a tool, MCP server, plugin, or connector failure rather than the model provider's own error.
pub(super) fn is_explicit_mcp_or_tool_prefix(msg_lower: &str) -> bool {
    let trimmed = strip_error_wrapper_prefix(msg_lower);
    if trimmed.starts_with("mcp ")
        || trimmed.starts_with("mcp_")
        || trimmed.starts_with("mcp-")
        || trimmed.starts_with("mcperror")
        || trimmed.starts_with("mcpserver")
        || trimmed.starts_with("tool_")
        || trimmed.starts_with("tool-")
        || trimmed.starts_with("toolerror")
        || trimmed.starts_with("tooloutput")
        || trimmed.starts_with("toolresult")
        || trimmed.starts_with("connector ")
        || trimmed.starts_with("connector_")
        || trimmed.starts_with("connector-")
    {
        return true;
    }
    if trimmed.starts_with("tool ") {
        return trimmed.contains(" failed")
            || trimmed.starts_with("tool error")
            || trimmed.starts_with("tool output")
            || trimmed.starts_with("tool result")
            || trimmed.starts_with("tool call")
            || trimmed.starts_with("tool execution");
    }
    if trimmed.starts_with("plugin ")
        || trimmed.starts_with("plugin_")
        || trimmed.starts_with("plugin-")
    {
        return trimmed.contains(" failed") || trimmed.contains(" error") || trimmed.contains(':');
    }
    false
}

fn is_provider_request_subject(subject: &str) -> bool {
    subject
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| {
            matches!(
                word,
                "aside"
                    | "request"
                    | "requests"
                    | "turn"
                    | "model"
                    | "api"
                    | "prompt"
                    | "session"
                    | "sampling"
                    | "completion"
                    | "chat"
                    | "generation"
                    | "stream"
                    | "remote"
            )
        })
}

fn has_fs_errno_context(trimmed: &str) -> bool {
    trimmed.contains("no such file")
        || trimmed.contains("permission denied")
        || trimmed.contains("enoent")
        || trimmed.contains("eacces")
        || trimmed.contains("eperm")
        || trimmed.contains("is a directory")
}

fn starts_with_fs_op_on_path(trimmed: &str) -> bool {
    for verb in ["open ", "stat ", "read ", "write "] {
        if let Some(rest) = trimmed.strip_prefix(verb) {
            let first_arg = rest.split_whitespace().next().unwrap_or_default();
            if is_path_or_uri_token(first_arg) || has_fs_errno_context(rest) {
                return true;
            }
        }
    }
    false
}

fn is_non_account_aside_line(line: &str) -> bool {
    let trimmed = strip_error_wrapper_prefix(line);
    if is_explicit_mcp_or_tool_prefix(trimmed) {
        return true;
    }
    if trimmed.starts_with("server ")
        && (trimmed.contains(" returned ") || trimmed.contains(" failed"))
        && !trimmed.contains("aside")
    {
        return true;
    }
    if let Some((prefix, _)) = trimmed.split_once(':') {
        let subject = prefix.trim();
        if (subject.ends_with(" failed") || subject.contains(" failed to "))
            && !is_provider_request_subject(subject)
        {
            return true;
        }
        if matches!(
            subject,
            "enospc" | "enoent" | "eacces" | "eperm" | "resource not found" | "file not found"
        ) {
            return true;
        }
    }
    if trimmed.contains("enospc")
        || trimmed.contains("disk quota")
        || trimmed.contains("filesystem quota")
        || trimmed.contains("no space left on device")
    {
        return true;
    }
    if starts_with_fs_op_on_path(trimmed)
        || trimmed.starts_with("failed reading ")
        || trimmed.starts_with("failed opening ")
        || trimmed.starts_with("resource not found")
        || trimmed.starts_with("file not found")
    {
        return true;
    }
    false
}

fn strip_trailing_line_col(mut token: &str) -> &str {
    for _ in 0..2 {
        let Some((head, tail)) = token.rsplit_once(':') else {
            break;
        };
        if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) {
            token = head;
        } else {
            break;
        }
    }
    token
}

fn is_path_or_uri_token(raw_token: &str) -> bool {
    let token = raw_token.trim_matches(|c: char| {
        matches!(
            c,
            '"' | '\''
                | '`'
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '<'
                | '>'
                | ','
                | ';'
                | ':'
                | '.'
        )
    });
    if token.is_empty() {
        return false;
    }
    if token.contains("://") || (token.starts_with('@') && token.contains('/')) {
        return true;
    }
    let base = strip_trailing_line_col(token);
    if base.contains('/') || base.contains('\\') {
        if base.starts_with("http/") {
            return false;
        }
        let slash_count = base.bytes().filter(|&b| b == b'/' || b == b'\\').count();
        let has_ext = base
            .rsplit(['/', '\\'])
            .next()
            .is_some_and(|seg| seg.contains('.'));
        if base.starts_with(['/', '.', '~'])
            || slash_count >= 2
            || has_ext
            || base.as_bytes().get(1) == Some(&b':')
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
        .any(|ext| base.len() > ext.len() && base.ends_with(ext))
}

/// Drops URI, scoped-package, filesystem path, and source-filename (`file.rs:12:3`) tokens so
/// paths never trigger rate-limit or status-code substring heuristics.
fn strip_paths_and_uris(line: &str) -> String {
    line.split_whitespace()
        .filter(|tok| !is_path_or_uri_token(tok))
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_trailing_detail_line(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with("resets ")
        || trimmed.starts_with("reset ")
        || trimmed.starts_with("retry after")
        || trimmed.starts_with("retry in")
        || trimmed.starts_with("try again")
        || trimmed.starts_with("upgrade to ")
        || trimmed.starts_with("request id")
        || trimmed.starts_with("request_id")
        || trimmed.starts_with("trace id")
        || trimmed.starts_with("correlation id")
}

/// Selects the final substantive error line from an Aside message (because `aside-acp` CLI joins
/// earlier stderr `Error:` lines with `\n`, leaving the terminal exit error last), keeping its
/// trailing detail lines (resets/upsells/request-id) for scoped `reset_at` extraction while
/// dropping earlier lines and rejecting tool/MCP/connector/plugin/OS-filesystem lines.
fn effective_aside_segment(raw_sanitized: &str) -> Option<AsideEffectiveSegment> {
    let raw_lines: Vec<&str> = raw_sanitized
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if raw_lines.is_empty() {
        return Some(AsideEffectiveSegment {
            raw_line: String::new(),
            effective_lower: String::new(),
            cleaned_lower: String::new(),
            raw_tail: String::new(),
        });
    }
    let norm_lines: Vec<String> = raw_lines.iter().map(|l| normalize_line(l)).collect();
    let mut idx = norm_lines.len() - 1;
    while idx > 0 && is_trailing_detail_line(&norm_lines[idx]) {
        idx -= 1;
    }
    if is_non_account_aside_line(&norm_lines[idx]) {
        return None;
    }
    let raw_line = strip_cli_error_prefix_preserving_case(raw_lines[idx]).to_owned();
    let effective_lower = normalize_line(&raw_line);
    let cleaned_lower = strip_paths_and_uris(&effective_lower);
    let raw_tail = raw_lines[idx..].join("\n");
    Some(AsideEffectiveSegment {
        raw_line,
        effective_lower,
        cleaned_lower,
        raw_tail,
    })
}

fn first_sentence_lower(msg_lower: &str) -> &str {
    msg_lower
        .split(['.', ',', '\n'])
        .next()
        .unwrap_or_default()
        .trim()
}

/// Extracts an external connected provider name from Aside messages like
/// `"The openai-codex sign-in has expired."` or `"The OpenAI Codex sign-in has expired."`,
/// returning `None` for Aside's own sign-in or bare `"The sign-in has expired."`.
fn aside_connected_provider_auth_expired(raw_line: &str) -> Option<String> {
    let lower = raw_line.to_ascii_lowercase();
    let idx = lower.find(" sign-in has expired")?;
    let before_raw = raw_line[..idx].trim();
    let before_lower = lower[..idx].trim();
    let (provider_raw, provider_lower) = if let Some(stripped) = before_lower.strip_prefix("the ") {
        (before_raw[4..].trim(), stripped.trim())
    } else {
        (before_raw, before_lower)
    };
    if provider_raw.is_empty() || provider_raw.len() > 48 {
        return None;
    }
    let words: Vec<&str> = provider_lower.split_whitespace().collect();
    if words.is_empty() || words.len() > 4 {
        return None;
    }
    if words.iter().any(|w| {
        matches!(
            *w,
            "aside"
                | "your"
                | "this"
                | "my"
                | "the"
                | "a"
                | "an"
                | "account"
                | "user"
                | "session"
                | "token"
                | "remote"
        )
    }) {
        return None;
    }
    if !provider_raw
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'-' | b'_' | b'.'))
    {
        return None;
    }
    let normalized = provider_raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    Some(normalized)
}

fn is_aside_signed_out_message(cleaned_line: &str) -> bool {
    matches!(
        first_sentence_lower(cleaned_line),
        "sign in first"
            | "not signed in"
            | "you are not signed in"
            | "you're not signed in"
            | "signed out"
            | "open aside and sign in first"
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

/// Tight confirmation gate for `kind == "signed_out" | "auth_required"` and `-32000`/`401` so
/// unrelated errors containing unlucky substrings (`240123 tokens`, `position 4012`, `OAuth page`,
/// or a third-party `GitHub API error: 401 Unauthorized`) never close the Aside account.
fn is_confirmed_aside_auth_line(raw_line: &str, cleaned_line: &str) -> bool {
    if is_aside_auth_message_line(raw_line, cleaned_line) {
        return true;
    }
    let first = first_sentence_lower(cleaned_line);
    matches!(
        first,
        "401"
            | "http 401"
            | "401 unauthorized"
            | "http 401 unauthorized"
            | "http/1.1 401 unauthorized"
            | "http/2 401 unauthorized"
            | "account not found"
    ) || cleaned_line.starts_with("401 unauthorized:")
        || cleaned_line.starts_with("http 401 unauthorized:")
        || cleaned_line.starts_with("account not found:")
        || cleaned_line.starts_with("authentication required:")
        || cleaned_line.starts_with("unauthorized:")
        || cleaned_line.contains("while verifying sign-in")
}

pub(super) fn is_aside_billing_required(
    error: &PromptError,
    kind: Option<&str>,
    cleaned_line: &str,
) -> bool {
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

pub(super) fn is_aside_credits_depleted(kind: Option<&str>, cleaned_line: &str) -> bool {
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
pub(super) fn is_aside_rate_limited(
    error: &PromptError,
    kind: Option<&str>,
    cleaned_line: &str,
) -> bool {
    (kind == Some("rate_limited")
        && (cleaned_line.is_empty() || has_aside_rate_limit_hint(cleaned_line)))
        || cleaned_line.contains("too_many_requests")
        || (error.code == ASIDE_RATE_LIMITED_CODE && is_rate_limit_or_quota(0, cleaned_line))
}

/// Prepare the cleaned effective line and scoped `raw_tail` for `prompt_account_signal("aside", ...)`.
/// Returns `None` when the error must not emit any Aside account signal (closed browser, non-account
/// kind, tool/MCP/OS-path error, or connected-provider sign-in expiry).
pub(super) fn aside_signal_context<'a>(error: &'a PromptError) -> Option<AsideSignalContext<'a>> {
    let kind = aside_error_kind(error.data.as_ref());
    let raw_sanitized = sanitize_aside_message(error, &[]);
    let full_lower = normalize_line(&raw_sanitized);
    if is_aside_browser_closed(kind, &full_lower) || is_aside_non_account_kind(kind) {
        return None;
    }
    let segment = effective_aside_segment(&raw_sanitized)?;
    // A connected provider's expired sign-in surfaces AuthRequired naming that provider,
    // never quarantining the whole Aside account.
    if aside_connected_provider_auth_expired(&segment.raw_line).is_some() {
        return None;
    }
    Some(AsideSignalContext {
        kind,
        cleaned: segment.cleaned_lower,
        raw_tail: segment.raw_tail,
    })
}

/// Classify an Aside `session/prompt` JSON-RPC error as an authentication/sign-in failure,
/// returning a secret-free user-facing prompt for `EngineEvent::AuthRequired`.
pub fn classify_aside_prompt_auth_error(error: &PromptError) -> Option<String> {
    let kind = aside_error_kind(error.data.as_ref());
    let raw_sanitized = sanitize_aside_message(error, &[]);
    let full_lower = normalize_line(&raw_sanitized);
    if is_aside_browser_closed(kind, &full_lower)
        || is_aside_non_account_kind(kind)
        || kind == Some("rate_limited")
    {
        return None;
    }
    let segment = effective_aside_segment(&raw_sanitized)?;
    if let Some(provider) = aside_connected_provider_auth_expired(&segment.raw_line) {
        return Some(format!(
            "The {provider} sign-in connected in Aside has expired. Reconnect {provider} in Aside settings, then try again."
        ));
    }
    const SIGNED_OUT_MSG: &str =
        "Aside is signed out. Sign in inside Aside or run `aside login`, then try again.";
    const AUTH_EXPIRED_MSG: &str = "Aside authentication expired or was rejected. Sign in again in Aside or check your Remote Control token.";
    let auth_confirmed = segment.cleaned_lower.is_empty()
        || is_confirmed_aside_auth_line(&segment.effective_lower, &segment.cleaned_lower);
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
        return Some(if is_aside_signed_out_message(&segment.cleaned_lower) {
            SIGNED_OUT_MSG.to_owned()
        } else {
            AUTH_EXPIRED_MSG.to_owned()
        });
    }
    if error.code == ASIDE_RATE_LIMITED_CODE {
        if is_aside_auth_message_line(&segment.effective_lower, &segment.cleaned_lower)
            && !is_aside_rate_limit_text(&segment.cleaned_lower)
            && !is_aside_credits_depleted(kind, &segment.cleaned_lower)
            && !is_aside_billing_required(error, kind, &segment.cleaned_lower)
        {
            return Some(if is_aside_signed_out_message(&segment.cleaned_lower) {
                SIGNED_OUT_MSG.to_owned()
            } else {
                AUTH_EXPIRED_MSG.to_owned()
            });
        }
        return None;
    }
    if is_aside_auth_message_line(&segment.effective_lower, &segment.cleaned_lower) {
        return Some(if is_aside_signed_out_message(&segment.cleaned_lower) {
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
    let raw_sanitized = sanitize_aside_message(error, extra_secrets);
    let full_lower = normalize_line(&raw_sanitized);
    if is_aside_browser_closed(kind, &full_lower) || is_aside_non_account_kind(kind) {
        return None;
    }
    let segment = effective_aside_segment(&raw_sanitized)?;
    // Check depleted credits before billing upsells so a weekly-credit limit mentioning
    // "Upgrade to Pro" stays a temporary usage limit with its reset timestamp intact.
    if is_aside_credits_depleted(kind, &segment.cleaned_lower) {
        let reset_at = extract_reset_at(&segment.raw_tail, error.data.as_ref(), extra_secrets);
        let message = format_usage_limit_message("Aside", reset_at.as_deref());
        return Some((message, reset_at));
    }
    if is_aside_billing_required(error, kind, &segment.cleaned_lower) {
        return Some((
            "Aside plan or billing upgrade required. Check your Aside subscription and credits."
                .to_owned(),
            None,
        ));
    }
    let is_limit = is_aside_rate_limited(error, kind, &segment.cleaned_lower)
        || is_rate_limit_or_quota(error.code, &segment.cleaned_lower);
    if !is_limit {
        return None;
    }
    let reset_at = extract_reset_at(&segment.raw_tail, error.data.as_ref(), extra_secrets);
    let message = format_usage_limit_message("Aside", reset_at.as_deref());
    Some((message, reset_at))
}
