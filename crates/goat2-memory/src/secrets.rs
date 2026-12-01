//! Secret detection guard for memory writes.
//!
//! Uses `goat2-secret-redaction` plus explicit credential pattern rules.
//! Never echoes matched secret values in errors.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;

struct SecretPattern {
    id: &'static str,
    regex: Regex,
}

static EXTRA_PATTERNS: LazyLock<Vec<SecretPattern>> = LazyLock::new(|| {
    vec![
        SecretPattern {
            id: "pem_private_key",
            regex: Regex::new(r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----")
                .expect("pem_private_key regex compiles"),
        },
        SecretPattern {
            id: "api_key_sk",
            regex: Regex::new(r"\bsk-(?:proj-|ant-|live-|test-)?[A-Za-z0-9_-]{20,}\b")
                .expect("api_key_sk regex compiles"),
        },
        SecretPattern {
            id: "github_token",
            regex: Regex::new(r"\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})\b")
                .expect("github_token regex compiles"),
        },
        SecretPattern {
            id: "aws_access_key",
            regex: Regex::new(r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b")
                .expect("aws_access_key regex compiles"),
        },
        SecretPattern {
            id: "slack_token",
            regex: Regex::new(r"\bxox[baprs]-[0-9A-Za-z-]{10,}\b")
                .expect("slack_token regex compiles"),
        },
    ]
});

/// Scans `content` for secrets. Returns `Ok(())` if clean, or `Err(sorted_rule_ids)` if any
/// secret pattern matched. Matched values are never returned.
pub fn scan_for_secrets(content: &str) -> Result<(), Vec<String>> {
    let mut matched = BTreeSet::new();

    if goat2_secret_redaction::redact_text(content) != content {
        matched.insert("secret_redaction".to_owned());
    }

    for pat in EXTRA_PATTERNS.iter() {
        if pat.regex.is_match(content) {
            matched.insert(pat.id.to_owned());
        }
    }

    if matched.is_empty() {
        Ok(())
    } else {
        Err(matched.into_iter().collect())
    }
}
