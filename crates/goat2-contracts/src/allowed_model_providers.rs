//! Allowed model providers host governance policy (`HostSettings::allowed_model_providers`).
//!
//! When empty, all configured and enabled providers are permitted (default, backward compatible).
//! When non-empty, only providers matching an allowlisted identifier (instance id, driver kind, or
//! ACP registry agent id, matched case-insensitively on ASCII) may run.
//!
//! Entries are validated strictly (fail-closed) on both `settings.json` load and `update_settings`:
//! an invalid or oversized list is never silently trimmed, so a corrupt settings file refuses to
//! load authoritatively and the host fails closed rather than weakening the allowlist.

use std::collections::HashSet;

use serde::{Deserialize, Deserializer, de};

/// Maximum number of entries permitted in [`crate::HostSettings::allowed_model_providers`].
pub const MAX_ALLOWED_MODEL_PROVIDERS: usize = 128;

/// Maximum UTF-8 byte length of one entry in [`crate::HostSettings::allowed_model_providers`].
pub const MAX_ALLOWED_MODEL_PROVIDER_LEN: usize = 128;

/// Normalize one provider identifier (instance id, driver kind, or registry agent id),
/// returning `None` if empty, oversized, or containing disallowed characters.
pub fn normalize(value: &str) -> Option<String> {
    if value.chars().any(char::is_control) {
        return None;
    }
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_ALLOWED_MODEL_PROVIDER_LEN {
        return None;
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
    {
        return None;
    }
    Some(trimmed.to_owned())
}

/// Validate and deduplicate (case-insensitively on ASCII, preserving first casing) a list of
/// allowed model provider identifiers. The error message names no entry.
pub fn clean(entries: Vec<String>) -> Result<Vec<String>, &'static str> {
    if entries.len() > MAX_ALLOWED_MODEL_PROVIDERS {
        return Err("allowed model providers lists more than 128 entries");
    }
    let mut seen = HashSet::with_capacity(entries.len());
    let mut out = Vec::with_capacity(entries.len());
    for raw in entries {
        let normalized = normalize(&raw)
            .ok_or("allowed model providers holds an invalid provider identifier")?;
        if seen.insert(normalized.to_ascii_lowercase()) {
            out.push(normalized);
        }
    }
    Ok(out)
}

/// Whether a provider identified by `instance_id`, `driver`, and optional `acp_agent_id` is
/// allowed by `allowlist`.
///
/// - An empty `allowlist` allows every provider.
/// - A non-empty `allowlist` allows only exact case-insensitive ASCII matches against
///   `instance_id`, `driver`, or `acp_agent_id`.
pub fn provider_is_allowed(
    allowlist: &[String],
    instance_id: &str,
    driver: Option<&str>,
    acp_agent_id: Option<&str>,
) -> bool {
    if allowlist.is_empty() {
        return true;
    }
    let instance_id = instance_id.trim();
    let driver = driver.map(str::trim).filter(|s| !s.is_empty());
    let acp_agent_id = acp_agent_id.map(str::trim).filter(|s| !s.is_empty());
    allowlist.iter().any(|entry| {
        let entry = entry.trim();
        !entry.is_empty()
            && (entry.eq_ignore_ascii_case(instance_id)
                || driver.is_some_and(|d| entry.eq_ignore_ascii_case(d))
                || acp_agent_id.is_some_and(|a| entry.eq_ignore_ascii_case(a)))
    })
}

/// Strict deserializer for [`crate::HostSettings::allowed_model_providers`] (settings file and
/// host frames): rejects invalid entries or >128 items rather than silently dropping them.
pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    clean(Vec::<String>::deserialize(d)?).map_err(de::Error::custom)
}

/// Strict deserializer for `ClientFrame::UpdateSettings::allowed_model_providers`: absent stays
/// absent, `null` and invalid lists are refused.
pub fn deserialize_present_boxed<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Box<Vec<String>>>, D::Error> {
    clean(Vec::<String>::deserialize(d)?)
        .map(|v| Some(Box::new(v)))
        .map_err(de::Error::custom)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_trims_and_deduplicates_case_insensitively() {
        let cleaned = clean(vec![
            " codex ".into(),
            "ClaudeAgent".into(),
            "CODEX".into(),
            "antigravity".into(),
        ])
        .expect("valid allowlist");
        assert_eq!(cleaned, vec!["codex", "ClaudeAgent", "antigravity"]);
    }

    #[test]
    fn clean_rejects_blank_control_chars_whitespace_and_oversized() {
        for bad in ["", "   ", "codex\n", "a b", "foo/bar", "../etc", "a;b"] {
            assert!(
                clean(vec![bad.into()]).is_err(),
                "expected {bad:?} to be rejected"
            );
        }
        assert!(clean(vec!["a".repeat(MAX_ALLOWED_MODEL_PROVIDER_LEN + 1)]).is_err());
        let too_many: Vec<String> = (0..=MAX_ALLOWED_MODEL_PROVIDERS)
            .map(|i| format!("p{i}"))
            .collect();
        assert!(clean(too_many).is_err());
    }

    #[test]
    fn provider_is_allowed_matches_instance_driver_or_acp_agent_id() {
        let empty: Vec<String> = Vec::new();
        assert!(provider_is_allowed(&empty, "codex", Some("codex"), None));

        let allow = vec!["claudeAgent".into(), "codex-work".into(), "my-acp".into()];
        assert!(provider_is_allowed(
            &allow,
            "claude-team",
            Some("claudeAgent"),
            None
        ));
        assert!(provider_is_allowed(
            &allow,
            "codex-work",
            Some("codex"),
            None
        ));
        assert!(!provider_is_allowed(&allow, "codex", Some("codex"), None));
        assert!(provider_is_allowed(
            &allow,
            "acp-1",
            Some("acpRegistry"),
            Some("MY-ACP")
        ));
        assert!(!provider_is_allowed(
            &allow,
            "antigravity",
            Some("antigravity"),
            None
        ));
    }
}
