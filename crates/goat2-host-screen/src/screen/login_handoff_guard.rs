//! Guardrails preventing raw login handoffs when a matching saved login already exists in the vault.
//!
//! When the host's metadata-only vault index (`ManagedSecretsVault::list`, never reading raw secret
//! values) already holds a credential matching the requested sign-in origin, a raw `handoff.create`
//! login request requires either:
//! - a recent `tab.fillLogin` attempt recorded for `(thread_id, origin)`, OR
//! - an explicit, non-boilerplate `reason` explaining why the saved credential cannot be used.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use goat2_contracts::{ManagedSecretEntry, VaultAgentAccessPolicy, VaultItemKind};

use crate::secrets::{
    BlockedActionKind, ManagedSecretsVault, evaluate_url, normalize_secret_origin, saved_for_origin,
};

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

/// Returns `true` when the list holds a login saved for exactly this site. A site where agents may never fill counts as
/// having none, because the refusal sends the agent to `tab.fillLogin`.
pub fn entries_have_matching_saved_login(entries: &[ManagedSecretEntry], origin: &str) -> bool {
    let Some(origin) = normalize_secret_origin(origin) else {
        return false;
    };
    let is_login = |entry: &ManagedSecretEntry| {
        entry.vault.as_ref().is_some_and(|item| {
            item.item_kind == Some(VaultItemKind::Login)
                && item.agent_access != Some(VaultAgentAccessPolicy::NeverShare)
        })
    };
    evaluate_url(&origin, BlockedActionKind::SecretFill).is_allowed()
        && (entries.iter()).any(|e| is_login(e) && saved_for_origin(e.domain.as_deref(), &origin))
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
