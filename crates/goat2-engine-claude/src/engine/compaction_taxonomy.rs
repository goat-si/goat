//! Compaction failure and gateway context-limit error taxonomy for Claude-protocol streams.
//!
//! Covers three invariants:
//! 1. Failed automatic-compaction result and system frames surface explicitly as context-limit
//!    exhaustion (never silently succeeding or triggering empty-reply follow-up loops).
//! 2. Gateway HTTP 500 context-overflow errors (`"input token limit is <n>"` /
//!    `"Input exceeds the context limit"`) classify as Context Full while strictly excluding
//!    per-minute / TPM / RPM rate limits.
//! 3. Model refusal payloads advertising accepted/supported model lists are parsed into sanitized
//!    model slugs so users see actionable model alternatives.

use serde_json::Value;

/// Explicit turn failure reason when automatic compaction fails due to context exhaustion.
pub(crate) const AUTO_COMPACT_EXHAUSTED_MESSAGE: &str = "Claude stopped: automatic compaction failed because the prompt exceeds the model's context window. Run /compact or start a new thread.";

/// Explicit turn failure reason when a request exceeds the model's context window.
pub(crate) const CONTEXT_FULL_MESSAGE: &str = "Claude stopped: the prompt exceeds the model's context window. Run /compact or start a new thread.";

/// Maximum number of advertised accepted model slugs extracted from one refusal payload.
const MAX_ACCEPTED_MODELS: usize = 32;

/// Maximum length of a single extracted model slug.
const MAX_MODEL_SLUG_LEN: usize = 128;

/// Maximum JSON walk nodes when searching refusal payloads for model-list fields.
const MAX_JSON_NODES: usize = 128;

/// Structured classification of a gateway Context Full error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayContextFull {
    /// Parsed token limit when the error reported `"input token limit is <n>"`.
    pub token_limit: Option<u64>,
}

impl GatewayContextFull {
    pub fn message(&self) -> String {
        match self.token_limit {
            Some(limit) => format!(
                "Claude stopped: the prompt exceeds the model's context window (input token limit is {limit}). Run /compact or start a new thread."
            ),
            None => CONTEXT_FULL_MESSAGE.to_owned(),
        }
    }
}

/// True when a `system` `status` frame (`SDKStatusMessage`) carries a `compact_error` or
/// `compact_result` (`'success' | 'failed'`) field.
pub(crate) fn is_status_compaction_frame(message: &Value) -> bool {
    message.get("compact_error").is_some_and(|v| !v.is_null())
        || message.get("compact_result").is_some_and(|v| !v.is_null())
}

/// Extract an error summary from a `system` compaction or `status` frame when compaction failed.
pub(crate) fn compaction_system_error(message: &Value) -> Option<String> {
    if let Some(err) = message.get("compact_error") {
        if let Some(text) = err.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            return Some(text.to_owned());
        }
        if let Some(text) = err
            .get("message")
            .or_else(|| err.get("error"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(text.to_owned());
        }
    }
    if let Some(res) = message.get("compact_result")
        && let Some(text) = res
            .get("error")
            .or_else(|| res.get("message"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        return Some(text.to_owned());
    }
    message
        .get("compact_metadata")
        .and_then(|m| m.get("error"))
        .and_then(Value::as_str)
        .or_else(|| message.get("error").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// True when a `system` compaction or `status` frame reports that automatic compaction failed.
pub(crate) fn is_compaction_system_failure(subtype: &str, message: &Value) -> bool {
    if matches!(
        subtype,
        "compaction_failed" | "auto_compaction_failed" | "auto_compact_failed"
    ) {
        return true;
    }
    if subtype == "status" {
        if message.get("compact_error").is_some_and(|v| !v.is_null()) {
            return true;
        }
        if let Some(res) = message.get("compact_result") {
            if let Some(text) = res.as_str() {
                return text.eq_ignore_ascii_case("failed") || text.eq_ignore_ascii_case("error");
            }
            let res_failed = res.get("failed").and_then(Value::as_bool) == Some(true)
                || res.get("ok").and_then(Value::as_bool) == Some(false)
                || res
                    .get("status")
                    .and_then(Value::as_str)
                    .is_some_and(|s| matches!(s, "failed" | "error"))
                || res
                    .get("error")
                    .and_then(Value::as_str)
                    .is_some_and(|e| !e.trim().is_empty());
            return res_failed;
        }
        return false;
    }
    if subtype != "compact_boundary" {
        return false;
    }
    let failed_status = message
        .get("status")
        .and_then(Value::as_str)
        .is_some_and(|s| matches!(s, "failed" | "error"));
    let meta = message.get("compact_metadata");
    let meta_failed = meta.and_then(|m| m.get("failed")).and_then(Value::as_bool) == Some(true)
        || meta
            .and_then(|m| m.get("status"))
            .and_then(Value::as_str)
            .is_some_and(|s| matches!(s, "failed" | "error"))
        || meta
            .and_then(|m| m.get("error"))
            .and_then(Value::as_str)
            .is_some_and(|e| !e.trim().is_empty());
    let top_error = message
        .get("error")
        .and_then(Value::as_str)
        .is_some_and(|e| !e.trim().is_empty());
    failed_status || meta_failed || top_error
}

/// True when a `result` frame represents a failed automatic compaction that must surface as
/// explicit context-limit exhaustion rather than succeeding or triggering a silent retry loop.
pub(crate) fn is_failed_auto_compaction_result(message: &Value) -> bool {
    if let Some(status) = message.get("api_error_status").and_then(Value::as_u64)
        && matches!(status, 401 | 403 | 429 | 502 | 503 | 504 | 529)
    {
        return false;
    }
    let terminal = message.get("terminal_reason").and_then(Value::as_str);
    if matches!(
        terminal,
        Some("compaction_failed" | "auto_compaction_failed" | "auto_compact_failed")
    ) {
        return true;
    }
    let subtype = message.get("subtype").and_then(Value::as_str).unwrap_or("");
    if matches!(
        subtype,
        "error_during_compaction" | "compaction_failed" | "auto_compaction_failed"
    ) {
        return true;
    }
    let is_error = message.get("is_error").and_then(Value::as_bool) == Some(true);
    if !is_error && subtype == "success" {
        return false;
    }
    let texts = collect_result_texts(message);
    texts
        .iter()
        .any(|text| is_auto_compaction_failure_text(text))
}

fn is_auto_compaction_failure_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    // Preserve account/billing/rate-limit/overload/network classifications when compaction failed
    // for a non-context reason.
    if contains_rate_limit_marker(&lower)
        || lower.contains("session limit")
        || lower.contains("weekly limit")
        || lower.contains("usage limit")
        || lower.contains("credit balance")
        || lower.contains("authentication")
        || lower.contains("invalid api key")
        || lower.contains("overloaded")
        || lower.contains("service unavailable")
        || lower.contains("network error")
        || lower.contains("connection reset")
        || lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("econnreset")
        || lower.contains("econnrefused")
    {
        return false;
    }
    let has_overflow_evidence = lower.contains("context window")
        || lower.contains("context limit")
        || lower.contains("context length")
        || lower.contains("prompt is too long")
        || lower.contains("token limit")
        || lower.contains("too many tokens");
    lower.contains("auto-compaction failed")
        || lower.contains("auto_compaction_failed")
        || lower.contains("auto-compact failed")
        || lower.contains("auto_compact_failed")
        || lower.contains("automatic compaction failed")
        || ((lower.contains("compaction failed")
            || lower.contains("error during compaction")
            || lower.contains("compaction"))
            && has_overflow_evidence)
}

/// True when `lower` (already lowercased) indicates a per-minute / TPM / RPM rate limit rather
/// than a single-request context-window overflow.
fn contains_rate_limit_marker(lower: &str) -> bool {
    const RATE_LIMIT_MARKERS: &[&str] = &[
        "tokens per minute",
        "input tokens per minute",
        "requests per minute",
        "per minute",
        "per-minute",
        "/minute",
        "/min",
        "rate limit",
        "rate_limit",
        "ratelimit",
        "too many requests",
        "quota exceeded",
        "resource_exhausted",
    ];
    if RATE_LIMIT_MARKERS.iter().any(|m| lower.contains(m)) {
        return true;
    }
    has_ascii_word(lower, "tpm") || has_ascii_word(lower, "rpm") || has_ascii_word(lower, "itpm")
}

fn has_ascii_word(haystack: &str, needle: &str) -> bool {
    let joins = |c: char| c.is_ascii_alphanumeric() || c == '_';
    haystack.match_indices(needle).any(|(at, _)| {
        !haystack[..at].chars().next_back().is_some_and(joins)
            && !haystack[at + needle.len()..]
                .chars()
                .next()
                .is_some_and(joins)
    })
}

/// Parse `"input token limit is <n>"` (case-insensitive, optional commas/underscores in `<n>`).
fn parse_input_token_limit(lower: &str) -> Option<u64> {
    const NEEDLE: &str = "input token limit is ";
    for (at, _) in lower.match_indices(NEEDLE) {
        let rest = lower[at + NEEDLE.len()..].trim_start();
        let raw_num: String = rest
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == ',' || *c == '_')
            .collect();
        let digits: String = raw_num.chars().filter(char::is_ascii_digit).collect();
        if let Ok(limit) = digits.parse::<u64>()
            && limit > 0
        {
            return Some(limit);
        }
    }
    None
}

/// Classify gateway HTTP 500 (or equivalent gateway overflow) responses stating
/// `"input token limit is <n>"` or `"Input exceeds the context limit"` as Context Full, strictly
/// excluding HTTP 429 and any per-minute / TPM / RPM rate-limit errors.
pub fn classify_gateway_context_full(
    status: Option<u64>,
    texts: &[&str],
) -> Option<GatewayContextFull> {
    if status == Some(429) {
        return None;
    }
    // Only consider HTTP 500 / 400 / 413 or unspecified status (when text names the overflow).
    if let Some(code) = status
        && !matches!(code, 400 | 413 | 500)
    {
        return None;
    }
    let combined = texts.join("\n");
    if combined.trim().is_empty() {
        return None;
    }
    let lower = combined.to_ascii_lowercase();
    if contains_rate_limit_marker(&lower) {
        return None;
    }
    if let Some(limit) = parse_input_token_limit(&lower) {
        return Some(GatewayContextFull {
            token_limit: Some(limit),
        });
    }
    if lower.contains("input exceeds the context limit")
        || lower.contains("exceeds the context limit")
        || lower.contains("input exceeds context limit")
        || lower.contains("prompt is too long")
        || lower.contains("context length exceeded")
    {
        return Some(GatewayContextFull { token_limit: None });
    }
    None
}

/// Extract sanitized advertised accepted/supported model slugs from refusal text and optional JSON
/// payload.
pub fn extract_accepted_models(texts: &[&str], payload: Option<&Value>) -> Vec<String> {
    let mut models = Vec::new();
    if let Some(value) = payload {
        let mut budget = MAX_JSON_NODES;
        collect_models_from_json(value, 0, &mut budget, &mut models);
    }
    for text in texts {
        if let Ok(parsed) = serde_json::from_str::<Value>(text) {
            let mut budget = MAX_JSON_NODES;
            collect_models_from_json(&parsed, 0, &mut budget, &mut models);
        } else if let Some(start) = text.find('{')
            && let Some(end) = text.rfind('}')
            && end > start
            && let Ok(parsed) = serde_json::from_str::<Value>(&text[start..=end])
        {
            let mut budget = MAX_JSON_NODES;
            collect_models_from_json(&parsed, 0, &mut budget, &mut models);
        }
        collect_models_from_text(text, &mut models);
    }
    models
}

/// Format an extracted accepted-models list as concise user guidance.
pub fn format_accepted_models_guidance(models: &[String]) -> Option<String> {
    if models.is_empty() {
        return None;
    }
    Some(format!("Accepted models: {}.", models.join(", ")))
}

const MODEL_LIST_JSON_KEYS: &[&str] = &[
    "accepted_models",
    "acceptedModels",
    "supported_models",
    "supportedModels",
    "allowed_models",
    "allowedModels",
    "available_models",
    "availableModels",
    "valid_models",
    "validModels",
];

fn collect_models_from_json(
    value: &Value,
    depth: usize,
    budget: &mut usize,
    out: &mut Vec<String>,
) {
    if depth > 8 || *budget == 0 || out.len() >= MAX_ACCEPTED_MODELS {
        return;
    }
    *budget -= 1;
    match value {
        Value::Object(map) => {
            for (key, val) in map {
                if MODEL_LIST_JSON_KEYS.contains(&key.as_str()) {
                    match val {
                        Value::Array(items) => {
                            for item in items {
                                if let Some(slug) = item.as_str() {
                                    push_valid_model(slug, out);
                                }
                            }
                        }
                        Value::String(s) => {
                            for part in s.split(',') {
                                push_valid_model(part, out);
                            }
                        }
                        _ => {}
                    }
                } else {
                    collect_models_from_json(val, depth + 1, budget, out);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_models_from_json(item, depth + 1, budget, out);
            }
        }
        _ => {}
    }
}

const TEXT_MODEL_LIST_LEADS: &[&str] = &[
    "accepted models:",
    "accepted models are:",
    "accepted models are ",
    "supported models:",
    "supported models are:",
    "supported models are ",
    "allowed models:",
    "allowed models are:",
    "allowed models are ",
    "available models:",
    "available models are:",
    "available models are ",
    "valid models:",
    "valid models are:",
    "valid models are ",
];

const GENERIC_ONE_OF_LEADS: &[&str] = &["must be one of:", "must be one of "];

fn collect_models_from_text(text: &str, out: &mut Vec<String>) {
    if out.len() >= MAX_ACCEPTED_MODELS {
        return;
    }
    let lower = text.to_ascii_lowercase();
    for lead in TEXT_MODEL_LIST_LEADS {
        for (at, _) in lower.match_indices(lead) {
            extract_models_after_lead(text, at + lead.len(), out);
        }
    }
    // Only match generic "must be one of" when model context immediately precedes it so unrelated
    // validation errors (e.g. `media_type must be one of: image/png`) never misclassify.
    for lead in GENERIC_ONE_OF_LEADS {
        for (at, _) in lower.match_indices(lead) {
            let prefix_start = at.saturating_sub(48);
            let mut safe_start = prefix_start;
            while safe_start < at && !lower.is_char_boundary(safe_start) {
                safe_start += 1;
            }
            if has_ascii_word(&lower[safe_start..at], "model") {
                extract_models_after_lead(text, at + lead.len(), out);
            }
        }
    }
}

fn extract_models_after_lead(text: &str, start: usize, out: &mut Vec<String>) {
    if start >= text.len() || out.len() >= MAX_ACCEPTED_MODELS {
        return;
    }
    let slice = text[start..].trim_start();
    let list_slice = if let Some(inner) = slice.strip_prefix('[') {
        inner.split(']').next().unwrap_or(inner)
    } else {
        let end = slice.find(['\n', '\r', ';', '}']).unwrap_or(slice.len());
        &slice[..end]
    };
    // Split on commas (and trailing "or <model>" in prose lists).
    for raw_item in list_slice.split(',') {
        let trimmed = raw_item.trim();
        let trimmed = trimmed
            .strip_prefix("or ")
            .or_else(|| trimmed.strip_prefix("and "))
            .unwrap_or(trimmed);
        // Stop if a sentence boundary followed the last model (`claude-sonnet-5-6. Please retry`).
        let candidate = trimmed
            .split_once(". ")
            .map_or(trimmed, |(before, _)| before)
            .trim_end_matches(['.', ')', ']', '"', '\'', '`'])
            .trim_start_matches(['(', '[', '"', '\'', '`']);
        push_valid_model(candidate, out);
    }
}

fn push_valid_model(raw: &str, out: &mut Vec<String>) {
    if out.len() >= MAX_ACCEPTED_MODELS {
        return;
    }
    let slug = raw
        .trim()
        .trim_matches(|c| matches!(c, '"' | '\'' | '`' | '[' | ']' | '(' | ')'))
        .trim_end_matches('.');
    if !is_valid_model_slug(slug) {
        return;
    }
    if !out.iter().any(|existing| existing == slug) {
        out.push(slug.to_owned());
    }
}

fn is_valid_model_slug(slug: &str) -> bool {
    if slug.is_empty() || slug.len() > MAX_MODEL_SLUG_LEN {
        return false;
    }
    let lower = slug.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return false;
    }
    let Some(first) = slug.bytes().next() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() {
        return false;
    }
    let has_letter = slug.bytes().any(|b| b.is_ascii_alphabetic());
    let valid_chars = slug.bytes().all(|b| {
        b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'_' | b'.' | b':' | b'/' | b'@' | b'[' | b']')
    });
    // Exclude plain English words that aren't model identifiers (real model slugs carry a
    // separator or digit, e.g. `claude-opus-5-6`, `gpt-6.3-astra`, `gemini-4-neon`, `opus4`).
    let has_model_shape = slug
        .bytes()
        .any(|b| b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.' | b':' | b'/'));
    has_letter && valid_chars && has_model_shape
}

/// Gather all textual error fields from a Claude `result` or `api_retry` JSON frame.
pub(crate) fn collect_result_texts(message: &Value) -> Vec<&str> {
    let mut texts = Vec::new();
    if let Some(res) = message.get("result").and_then(Value::as_str)
        && !res.trim().is_empty()
    {
        texts.push(res);
    }
    if let Some(errors) = message.get("errors").and_then(Value::as_array) {
        for err in errors {
            if let Some(text) = err.as_str()
                && !text.trim().is_empty()
            {
                texts.push(text);
            }
        }
    }
    if let Some(err) = message.get("error") {
        if let Some(text) = err.as_str()
            && !text.trim().is_empty()
        {
            texts.push(text);
        }
        if let Some(text) = err.get("message").and_then(Value::as_str)
            && !text.trim().is_empty()
        {
            texts.push(text);
        }
        if let Some(text) = err
            .get("error")
            .and_then(|inner| inner.get("message"))
            .and_then(Value::as_str)
            && !text.trim().is_empty()
        {
            texts.push(text);
        }
    }
    texts
}
