//! Guardrails preventing raw login handoffs when a matching saved login already exists in the vault.
//!
//! When the host's metadata-only vault index (`ManagedSecretsVault::list`, never reading raw secret
//! values) already holds a credential matching the requested sign-in origin, a raw `handoff.create`
//! login request requires either:
//! - a recent `tab.fillLogin` attempt recorded for `(thread_id, origin)`, OR
//! - an explicit, non-boilerplate `reason` explaining why the saved credential cannot be used.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::{LazyLock, Mutex};

use goat2_contracts::ManagedSecretEntry;
use url::Url;

use crate::secrets::{ManagedSecretsVault, normalize_secret_origin};

/// Refusal code emitted when a raw login handoff is blocked because a matching saved login exists.
pub const SAVED_LOGIN_HANDOFF_BLOCKED_CODE: &str = "saved_login_exists";

/// Rolling window (10 minutes) during which a recent `fill_login` attempt unlocks a login handoff.
pub const RECENT_FILL_LOGIN_WINDOW_MS: i64 = 10 * 60 * 1000;

/// Maximum number of `(thread_id, origin)` entries retained in the process-wide attempt ledger.
const MAX_TRACKED_FILL_LOGIN_ATTEMPTS: usize = 1024;

/// Minimum alphanumeric character length required for an explicit raw login handoff reason.
const MIN_EXPLICIT_REASON_ALNUM_CHARS: usize = 12;

/// Boilerplate reasons that do not explain why an existing saved login credential was bypassed.
const BOILERPLATE_LOGIN_REASONS: &[&str] = &[
    "login",
    "log in",
    "sign in",
    "sign-in",
    "signin",
    "auth",
    "authenticate",
    "authentication",
    "credentials",
    "credential",
    "password",
    "username",
    "account",
    "need login",
    "login required",
    "sign in required",
    "sign-in required",
    "please sign in",
    "please sign in now",
    "sign in please",
    "please log in",
    "please log in now",
    "log in please",
    "need to sign in",
    "need to log in",
    "need credentials",
    "enter credentials",
    "enter login",
    "user login",
];

/// Inputs evaluated by [`evaluate_login_handoff_guard`].
#[derive(Debug, Clone, Copy)]
pub struct LoginHandoffGuardInput<'a> {
    pub origin: &'a str,
    pub has_matching_saved_login: bool,
    pub has_recent_fill_login_attempt: bool,
    pub reason: Option<&'a str>,
}

/// Structured refusal returned when a raw login handoff is blocked by a matching saved login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginHandoffGuardRefusal {
    pub code: &'static str,
    pub message: String,
}

static RECENT_FILL_LOGIN_ATTEMPTS: LazyLock<Mutex<HashMap<(String, String), i64>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn now_epoch_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn normalize_origin_key(origin: &str) -> String {
    normalize_secret_origin(origin).unwrap_or_else(|| origin.trim().to_ascii_lowercase())
}

fn normalize_origin_host(origin: &str) -> Option<String> {
    let parsed = Url::parse(origin.trim()).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let host = parsed
        .host_str()?
        .trim_end_matches('.')
        .to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

fn normalize_entry_domain(domain: &str) -> Option<String> {
    let trimmed = domain.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return None;
    }

    // Handle full URLs (including wildcard URLs like `https://*.example.com/login`).
    let authority = if let Some(idx) = trimmed.find("://") {
        if let Ok(parsed) = Url::parse(trimmed)
            && matches!(parsed.scheme(), "http" | "https")
            && let Some(host) = parsed.host_str()
        {
            let h = host
                .strip_prefix("*.")
                .unwrap_or(host)
                .trim_start_matches('.')
                .trim_end_matches('.')
                .to_ascii_lowercase();
            return (!h.is_empty()).then_some(h);
        }
        let scheme = &trimmed[..idx];
        if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
            return None;
        }
        trimmed[idx + 3..]
            .split(['/', '?', '#'])
            .next()
            .unwrap_or("")
    } else {
        trimmed.split(['/', '?', '#']).next().unwrap_or("")
    };

    if authority.is_empty() {
        return None;
    }

    // Bracketed IPv6 literal with optional port: `[::1]`, `[::1]:8443`, `[2001:db8::1]`.
    if let Some(after_open) = authority.strip_prefix('[') {
        let close = after_open.find(']')?;
        let inner = &after_open[..close];
        let ip: Ipv6Addr = inner.parse().ok()?;
        return Some(format!("[{ip}]"));
    }

    // Bare IPv6 literal without brackets: `::1`, `2001:db8::1`.
    if let Ok(ip) = authority.parse::<Ipv6Addr>() {
        return Some(format!("[{ip}]"));
    }

    // Strip optional wildcard (`*.example.com`) and leading dots (`.example.com`), then drop port.
    let without_wildcard = authority.strip_prefix("*.").unwrap_or(authority);
    let without_leading_dots = without_wildcard.trim_start_matches('.');
    let host_part = without_leading_dots
        .split(':')
        .next()
        .unwrap_or("")
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host_part.is_empty() {
        return None;
    }
    Some(host_part)
}

fn is_ip_host(host: &str) -> bool {
    let bare = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    bare.parse::<IpAddr>().is_ok()
}

fn host_matches_domain(origin_host: &str, entry_domain: &str) -> bool {
    if origin_host == entry_domain {
        return true;
    }
    if is_ip_host(origin_host) || is_ip_host(entry_domain) {
        return false;
    }
    origin_host.ends_with(&format!(".{entry_domain}"))
}

/// Returns `true` when any metadata-only vault entry matches the sign-in `origin` host.
pub fn entries_have_matching_saved_login(entries: &[ManagedSecretEntry], origin: &str) -> bool {
    let Some(origin_host) = normalize_origin_host(origin) else {
        return false;
    };
    entries.iter().any(|entry| {
        entry
            .domain
            .as_deref()
            .and_then(normalize_entry_domain)
            .is_some_and(|domain| host_matches_domain(&origin_host, &domain))
    })
}

/// Checks the host vault's metadata index (never reading plaintext secret bytes) for a credential
/// matching `origin`.
pub fn vault_has_matching_saved_login(vault: &ManagedSecretsVault, origin: &str) -> bool {
    match vault.list() {
        Ok(entries) => entries_have_matching_saved_login(&entries, origin),
        Err(_) => false,
    }
}

/// Records a `fill_login` attempt for `(thread_id, origin)` at the current host clock.
pub fn record_fill_login_attempt(thread_id: &str, origin: &str) {
    record_fill_login_attempt_at(thread_id, origin, now_epoch_ms());
}

/// Deterministic clock-injected variant of [`record_fill_login_attempt`].
pub fn record_fill_login_attempt_at(thread_id: &str, origin: &str, now_ms: i64) {
    if thread_id.trim().is_empty() || origin.trim().is_empty() {
        return;
    }
    let key = (thread_id.to_owned(), normalize_origin_key(origin));
    let mut map = RECENT_FILL_LOGIN_ATTEMPTS
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let cutoff = now_ms.saturating_sub(RECENT_FILL_LOGIN_WINDOW_MS);
    map.retain(|_, ts| *ts >= cutoff);
    if map.len() >= MAX_TRACKED_FILL_LOGIN_ATTEMPTS
        && !map.contains_key(&key)
        && let Some(oldest_key) = map
            .iter()
            .min_by_key(|(_, ts)| **ts)
            .map(|(k, _)| k.clone())
    {
        map.remove(&oldest_key);
    }
    map.insert(key, now_ms);
}

/// Returns `true` when `(thread_id, origin)` recorded a `fill_login` attempt within the recent window.
pub fn has_recent_fill_login_attempt(thread_id: &str, origin: &str) -> bool {
    has_recent_fill_login_attempt_at(thread_id, origin, now_epoch_ms())
}

/// Deterministic clock-injected variant of [`has_recent_fill_login_attempt`].
pub fn has_recent_fill_login_attempt_at(thread_id: &str, origin: &str, now_ms: i64) -> bool {
    if thread_id.trim().is_empty() || origin.trim().is_empty() {
        return false;
    }
    let key = (thread_id.to_owned(), normalize_origin_key(origin));
    let mut map = RECENT_FILL_LOGIN_ATTEMPTS
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let cutoff = now_ms.saturating_sub(RECENT_FILL_LOGIN_WINDOW_MS);
    map.retain(|_, ts| *ts >= cutoff);
    map.get(&key)
        .is_some_and(|&ts| ts <= now_ms && now_ms.saturating_sub(ts) <= RECENT_FILL_LOGIN_WINDOW_MS)
}

/// Returns `true` when `reason` provides a substantive explanation rather than blank/generic text
/// or pure punctuation.
pub fn is_explicit_login_handoff_reason(reason: Option<&str>) -> bool {
    let Some(raw) = reason else {
        return false;
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let collapsed = trimmed
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    let normalized = collapsed.trim_end_matches(['.', '!', ':', ';']);
    if BOILERPLATE_LOGIN_REASONS.contains(&normalized) {
        return false;
    }
    let alnum_chars = trimmed.chars().filter(|c| c.is_alphanumeric()).count();
    alnum_chars >= MIN_EXPLICIT_REASON_ALNUM_CHARS
}

/// Enforces that a raw login handoff is only allowed when no matching saved login exists in the
/// vault, a recent `fill_login` attempt was made, or an explicit `reason` was supplied.
pub fn evaluate_login_handoff_guard(
    input: &LoginHandoffGuardInput<'_>,
) -> Result<(), LoginHandoffGuardRefusal> {
    if !input.has_matching_saved_login
        || input.has_recent_fill_login_attempt
        || is_explicit_login_handoff_reason(input.reason)
    {
        return Ok(());
    }
    Err(LoginHandoffGuardRefusal {
        code: SAVED_LOGIN_HANDOFF_BLOCKED_CODE,
        message: format!(
            "A saved login credential matching {} already exists in the vault. Attempt tab.fillLogin first, or pass an explicit reason explaining why a raw login handoff is required.",
            input.origin
        ),
    })
}
