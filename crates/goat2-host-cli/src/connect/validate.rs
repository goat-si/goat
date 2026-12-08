//! Validation of user-supplied connect arguments and of untrusted fields in Pen replies.

use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::Value;
use url::Url;

/// Validates a `--login-url` override: must be `https://` or loopback `http://`, with no
/// embedded credentials or control characters.
pub fn validate_login_url(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > 2048
        || trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return Err("login URL must be a valid https:// (or loopback http://) URL");
    }
    let parsed = Url::parse(trimmed)
        .map_err(|_| "login URL must be a valid https:// (or loopback http://) URL")?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("login URL must not include embedded credentials");
    }
    match parsed.scheme() {
        "https" => {
            if parsed.host_str().is_none() {
                return Err("login URL must include a host");
            }
        }
        "http" => {
            let is_loopback = matches!(
                parsed.host(),
                Some(url::Host::Domain(h)) if h.eq_ignore_ascii_case("localhost")
            ) || matches!(
                parsed.host(),
                Some(url::Host::Ipv4(ip)) if ip.is_loopback()
            ) || matches!(
                parsed.host(),
                Some(url::Host::Ipv6(ip)) if ip.is_loopback()
            );
            if !is_loopback {
                return Err("non-loopback login URL must use https://");
            }
        }
        _ => return Err("login URL must use https:// (or http:// for loopback)"),
    }
    Ok(trimmed.trim_end_matches('/').to_owned())
}

/// Validates a target identifier for `goat2 connect revoke <target_id>`.
pub fn validate_target_id(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    let b = trimmed.as_bytes();
    if !(1..=128).contains(&b.len())
        || !b[0].is_ascii_alphanumeric()
        || !b
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-' | b':'))
    {
        return Err("target id must be 1..=128 ASCII identifier characters");
    }
    Ok(trimmed.to_owned())
}

/// Validates an invite/join token or `goat2://connect/join?token=...` URI without echoing it.
pub fn validate_join_token(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 2048
        || !trimmed.bytes().all(|b| (33..=126).contains(&b))
    {
        return Err("join token must be non-empty printable ASCII without spaces");
    }
    if trimmed.starts_with("goat2://")
        && let Ok(parsed) = Url::parse(trimmed)
        && let Some((_, token)) = parsed
            .query_pairs()
            .find(|(k, _)| k == "code" || k == "token")
    {
        let extracted = token.trim();
        if extracted.is_empty()
            || extracted.len() > 2048
            || !extracted.bytes().all(|b| (33..=126).contains(&b))
        {
            return Err("join URI does not contain a valid token");
        }
        return Ok(extracted.to_owned());
    }
    Ok(trimmed.to_owned())
}

pub(super) fn millis_to_rfc3339(ms: i64) -> Option<String> {
    if ms <= 0 {
        return None;
    }
    DateTime::<Utc>::from_timestamp_millis(ms)
        .map(|dt| dt.to_rfc3339_opts(SecondsFormat::Secs, true))
}

pub(super) fn parse_rfc3339_or_millis(val: &Value) -> Option<String> {
    val.as_str()
        .map(str::trim)
        .filter(|s| goat2_contracts::serde_util::is_rfc3339(s))
        .map(str::to_owned)
        .or_else(|| val.as_i64().and_then(millis_to_rfc3339))
}

pub(super) fn valid_trimmed_field(raw: &str, max_chars: usize) -> Option<String> {
    let trimmed = raw.trim();
    let count = trimmed.chars().count();
    if (1..=max_chars).contains(&count)
        && !trimmed
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

pub(super) fn valid_opt_email(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let count = trimmed.chars().count();
    if (3..=320).contains(&count)
        && !trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '\u{2028}' | '\u{2029}'))
        && trimmed
            .split_once('@')
            .is_some_and(|(local, domain)| !local.is_empty() && !domain.is_empty())
    {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

pub(super) fn valid_opt_http_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let count = trimmed.chars().count();
    let lower = trimmed.get(..8).unwrap_or(trimmed).to_ascii_lowercase();
    if (1..=2048).contains(&count)
        && (lower.starts_with("https://") || lower.starts_with("http://"))
        && !trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

pub(super) fn non_empty_id(val: Option<&str>) -> Option<String> {
    val.map(str::trim)
        .filter(|s| !s.is_empty() && validate_target_id(s).is_ok())
        .map(str::to_owned)
}
