//! Projection and sanitization for `human_approval/1` signed display cards.
//!
//! Security invariants:
//! - Requires explicit `schema == "human_approval/1"` on the card object.
//! - Reads signed fields strictly from the `human_approval/1` object (never falling back
//!   to unsigned root request fields like agent-written `summary`).
//! - Safe origin-only display (`scheme://host[:port]` for HTTP/HTTPS URLs only; strips
//!   userinfo, path, query, fragment; rejects non-HTTP(S) schemes and non-URL strings).
//! - Secret values and secret-named display fields are redacted via `goat2-secret-redaction`
//!   plus delimiter-aware case-insensitive URL credential scrubbing.
//! - `unverifiedAgentReason` stays isolated from `signedDisplayFields` with BiDi control
//!   characters stripped so untrusted agent prose cannot spoof layout direction.

use serde_json::{Map, Value};
use url::Url;

use super::types::{
    AgentApprovalsError, ApprovalRiskClass, HumanApprovalCardProjection, SignedDisplayField,
};

const HUMAN_APPROVAL_SCHEMA: &str = "human_approval/1";
const REDACTED_PLACEHOLDER: &str = "[redacted]";

/// Projects structured `human_approval/1` display fields from an approval request wire JSON.
/// Returns `Ok(None)` when the request does not carry an explicit `human_approval/1` payload.
pub fn project_human_approval_card(
    wire_json: &str,
) -> Result<Option<HumanApprovalCardProjection>, AgentApprovalsError> {
    let root: Value = serde_json::from_str(wire_json)
        .map_err(|err| AgentApprovalsError::InvalidJson(err.to_string()))?;
    let Some(root_obj) = root.as_object() else {
        return Ok(None);
    };

    let Some(card_obj) = find_human_approval_object(root_obj) else {
        return Ok(None);
    };

    // Strict trust boundary: read signed fields ONLY from the verified `human_approval/1` object,
    // never falling back to unsigned root request fields (such as agent-authored `summary`).
    let action_summary = pick_str(
        card_obj,
        &["actionSummary", "action_summary", "summary", "action"],
    )
    .map(sanitize_display_value)
    .filter(|s| !s.is_empty())
    .unwrap_or_default();

    let target_host = pick_target_host(card_obj)
        .as_deref()
        .map(sanitize_display_value)
        .filter(|s| !s.is_empty());

    let scope = pick_str(card_obj, &["scope", "targetScope", "target_scope"])
        .map(sanitize_display_value)
        .filter(|s| !s.is_empty());

    let risk_class = pick_str(
        card_obj,
        &["riskClass", "risk_class", "riskTier", "risk_tier"],
    )
    .and_then(ApprovalRiskClass::parse_loose);

    let lease_ttl_seconds = pick_lease_ttl_seconds(card_obj);
    let lease_ttl_label = lease_ttl_seconds.map(format_lease_ttl);

    let safe_origin = pick_safe_origin(card_obj);

    let raw_fields = parse_signed_display_fields(
        card_obj
            .get("signedDisplayFields")
            .or_else(|| card_obj.get("signed_display_fields"))
            .or_else(|| card_obj.get("displayFields")),
    );
    let signed_display_fields = sanitize_display_fields(&raw_fields);

    let unverified_agent_reason = pick_str(
        card_obj,
        &[
            "unverifiedAgentReason",
            "unverified_agent_reason",
            "agentReason",
        ],
    )
    .and_then(sanitize_unverified_reason);

    if action_summary.is_empty()
        && target_host.is_none()
        && scope.is_none()
        && risk_class.is_none()
        && lease_ttl_seconds.is_none()
        && safe_origin.is_none()
        && signed_display_fields.is_empty()
        && unverified_agent_reason.is_none()
    {
        return Ok(None);
    }

    Ok(Some(HumanApprovalCardProjection {
        schema: HUMAN_APPROVAL_SCHEMA.to_owned(),
        action_summary,
        target_host,
        scope,
        risk_class,
        risk_tone: risk_class.map(|r| r.tone().to_owned()),
        lease_ttl_seconds,
        lease_ttl_label,
        safe_origin,
        signed_display_fields,
        unverified_agent_reason,
    }))
}

/// Formats a positive lease TTL in seconds (`15m`, `1h`, `1h 30m`, `45s`).
pub fn format_lease_ttl(seconds: i64) -> String {
    let clamped = seconds.max(1);
    let hours = clamped / 3600;
    let minutes = (clamped % 3600) / 60;
    let rem = clamped % 60;
    if hours > 0 && minutes > 0 {
        format!("{hours}h {minutes}m")
    } else if hours > 0 {
        format!("{hours}h")
    } else if minutes > 0 && rem > 0 {
        format!("{minutes}m {rem}s")
    } else if minutes > 0 {
        format!("{minutes}m")
    } else {
        format!("{clamped}s")
    }
}

/// Extracts a safe origin string (`scheme://host[:port]`) from an HTTP(S) URL.
/// Strips userinfo, path, query parameters, and fragments. Rejects non-HTTP(S) schemes.
pub fn extract_safe_origin(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsed = Url::parse(trimmed).ok()?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let host = parsed.host_str()?;
    if host.is_empty() {
        return None;
    }
    match parsed.port() {
        Some(port) => Some(format!("{scheme}://{host}:{port}")),
        None => Some(format!("{scheme}://{host}")),
    }
}

/// Sanitizes signed display fields, redacting any secret-named field and any embedded secrets.
pub(crate) fn sanitize_display_fields(fields: &[SignedDisplayField]) -> Vec<SignedDisplayField> {
    fields
        .iter()
        .filter_map(|field| {
            let label = strip_bidi_controls(field.label.trim());
            if label.is_empty() {
                return None;
            }
            let value = if is_secret_label(&label) {
                REDACTED_PLACEHOLDER.to_owned()
            } else {
                sanitize_display_value(&field.value)
            };
            Some(SignedDisplayField { label, value })
        })
        .collect()
}

/// Redacts embedded secrets/tokens and strips BiDi direction-spoofing controls.
pub fn sanitize_display_value(raw: &str) -> String {
    let stripped = strip_bidi_controls(raw.trim());
    let urls_scrubbed = scrub_inline_url_secrets(&stripped);
    goat2_secret_redaction::redact_text(&urls_scrubbed)
}

/// Sanitizes untrusted agent prose while keeping it plain text and BiDi-safe.
pub fn sanitize_unverified_reason(raw: &str) -> Option<String> {
    let stripped = strip_bidi_controls(raw).trim().to_owned();
    if stripped.is_empty() {
        return None;
    }
    let urls_scrubbed = scrub_inline_url_secrets(&stripped);
    let cleaned = goat2_secret_redaction::redact_text(&urls_scrubbed);
    if cleaned.trim().is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

fn find_human_approval_object(root: &Map<String, Value>) -> Option<&Map<String, Value>> {
    if is_human_approval_schema(root) {
        return Some(root);
    }
    for key in ["humanApproval", "human_approval", "display"] {
        if let Some(obj) = root.get(key).and_then(Value::as_object)
            && is_human_approval_schema(obj)
        {
            return Some(obj);
        }
    }
    if let Some(approval) = root.get("approval").and_then(Value::as_object) {
        if is_human_approval_schema(approval) {
            return Some(approval);
        }
        for key in ["humanApproval", "human_approval", "display"] {
            if let Some(obj) = approval.get(key).and_then(Value::as_object)
                && is_human_approval_schema(obj)
            {
                return Some(obj);
            }
        }
    }
    None
}

fn is_human_approval_schema(obj: &Map<String, Value>) -> bool {
    pick_str(obj, &["schema", "displaySchema", "display_schema"])
        .is_some_and(|s| s.eq_ignore_ascii_case(HUMAN_APPROVAL_SCHEMA))
}

fn pick_target_host(obj: &Map<String, Value>) -> Option<String> {
    if let Some(single) = pick_str(
        obj,
        &["targetHost", "target_host", "targetNode", "target_node"],
    ) {
        return Some(single.to_owned());
    }
    let nodes = obj
        .get("targetNodes")
        .or_else(|| obj.get("target_nodes"))
        .and_then(Value::as_array)?;
    let joined: Vec<&str> = nodes
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if joined.is_empty() {
        None
    } else {
        Some(joined.join(", "))
    }
}

fn pick_lease_ttl_seconds(obj: &Map<String, Value>) -> Option<i64> {
    for key in ["leaseTtlSeconds", "lease_ttl_seconds"] {
        if let Some(secs) = obj.get(key).and_then(Value::as_i64)
            && secs > 0
        {
            return Some(secs);
        }
    }
    for key in ["leaseTtlMs", "lease_ttl_ms"] {
        if let Some(ms) = obj.get(key).and_then(Value::as_i64)
            && ms > 0
        {
            return Some((ms.saturating_add(999)) / 1000);
        }
    }
    None
}

/// Origin strictly accepts `http://` or `https://` `scheme://host[:port]` URLs.
fn pick_safe_origin(obj: &Map<String, Value>) -> Option<String> {
    for key in ["originUrl", "origin_url", "origin", "requestOrigin"] {
        let Some(val) = obj.get(key) else {
            continue;
        };
        if let Some(raw) = val.as_str() {
            if let Some(origin) = extract_safe_origin(raw) {
                return Some(origin);
            }
            continue;
        }
        if let Some(origin_obj) = val.as_object()
            && let Some(url_str) = pick_str(origin_obj, &["url", "origin", "originUrl"])
            && let Some(origin) = extract_safe_origin(url_str)
        {
            return Some(origin);
        }
    }
    None
}

fn parse_signed_display_fields(value: Option<&Value>) -> Vec<SignedDisplayField> {
    let Some(items) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let obj = item.as_object()?;
            let label = pick_str(obj, &["label", "name"])?.to_owned();
            let value = pick_str(obj, &["value"]).unwrap_or_default().to_owned();
            Some(SignedDisplayField { label, value })
        })
        .collect()
}

fn is_secret_label(label: &str) -> bool {
    if goat2_secret_redaction::is_secret_name(label) {
        return true;
    }
    let lower = label.to_ascii_lowercase();
    let normalized = lower.replace([' ', '-', '.'], "_");
    goat2_secret_redaction::is_secret_name(&normalized)
        || normalized.contains("bearer")
        || normalized.contains("cookie")
        || normalized.contains("jwt")
        || normalized.contains("private_key")
        || normalized.contains("otp")
        || normalized == "session"
        || normalized.contains("session_id")
}

/// Scans text for HTTP(S) URLs case-insensitively at any delimiter/whitespace/paren/newline
/// boundary and replaces any URL carrying userinfo or sensitive query parameters with its origin.
/// Keeps `,`, `;`, and `)` inside userinfo/passwords intact while trimming trailing sentence/wrapper punctuation.
fn scrub_inline_url_secrets(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        let rest = &text[i..];
        let scheme_len = if starts_with_ignore_ascii_case(rest, "https://") {
            8
        } else if starts_with_ignore_ascii_case(rest, "http://") {
            7
        } else {
            0
        };
        if scheme_len > 0 {
            let mut raw_end = rest
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
                .unwrap_or(rest.len());
            if let Some(next_url) = find_next_http_scheme(&rest[scheme_len..raw_end]) {
                raw_end = scheme_len + next_url;
            }
            let mut end_rel = raw_end;
            while end_rel > scheme_len {
                let Some(last) = rest[..end_rel].chars().next_back() else {
                    break;
                };
                if matches!(last, ')' | ']' | '}' | ',' | ';' | '.') {
                    end_rel -= last.len_utf8();
                } else {
                    break;
                }
            }
            let candidate = &rest[..end_rel];
            if (candidate.contains('@') || candidate.contains('?'))
                && let Ok(parsed) = Url::parse(candidate)
            {
                let has_userinfo = !parsed.username().is_empty() || parsed.password().is_some();
                let has_sensitive_query = parsed.query_pairs().any(|(k, _)| is_secret_label(&k));
                if (has_userinfo || has_sensitive_query)
                    && let Some(origin) = extract_safe_origin(candidate)
                {
                    out.push_str(&origin);
                    i += end_rel;
                    continue;
                }
            }
            out.push_str(candidate);
            i += end_rel;
        } else if let Some(ch) = rest.chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn starts_with_ignore_ascii_case(haystack: &str, prefix: &str) -> bool {
    haystack
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

fn find_next_http_scheme(slice: &str) -> Option<usize> {
    for (idx, _) in slice.char_indices() {
        let tail = &slice[idx..];
        if starts_with_ignore_ascii_case(tail, "https://")
            || starts_with_ignore_ascii_case(tail, "http://")
        {
            return Some(idx);
        }
    }
    None
}

fn strip_bidi_controls(input: &str) -> String {
    input
        .chars()
        .filter(|&ch| {
            !matches!(
                ch,
                '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}'
            )
        })
        .collect()
}

fn pick_str<'a>(obj: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| obj.get(*key).and_then(Value::as_str).map(str::trim))
        .filter(|s| !s.is_empty())
}
