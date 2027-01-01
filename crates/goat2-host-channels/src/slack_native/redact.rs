//! Token redaction for every string the native Slack runtime returns, emits or logs
//! (`redactSlackTokens` / `redactSlackError` of `apps/engine-helper/src/slack/types.ts`).

use std::sync::LazyLock;

use regex::Regex;

static ROTATED_TOKEN: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\bxoxe\.xox[abceoprs]-[A-Za-z0-9-]+").ok());
static OAUTH_TOKEN: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\bxox[abceoprs]-[A-Za-z0-9-]+").ok());
static APP_TOKEN: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\bxapp-[A-Za-z0-9-]+").ok());
static BEARER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"(?i)\bBearer\s+[^\s"'`,;)}\]]+"#).ok());
static AUTHORIZATION: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"(?i)\b(Authorization\s*:\s*)[^\r\n"']+"#).ok());
static TICKET: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"(?i)([?&]ticket=)[^&\s"']+"#).ok());

/// What a string becomes when a redaction pattern failed to compile: nothing of it survives.
const FAIL_CLOSED: &str = "[redacted]";

/// Redacts Slack OAuth (`xox*-`, rotated `xoxe.xox*-`), app-level (`xapp-`) tokens, Socket Mode
/// `ticket` query values and `Bearer` / `Authorization` header values, then routes through
/// `goat2_secret_redaction` so shared secret prefixes and credentials are never bypassed.
pub fn redact_slack_tokens(text: &str) -> String {
    let steps: [(&LazyLock<Option<Regex>>, &str); 6] = [
        (&ROTATED_TOKEN, "[redacted-slack-token]"),
        (&OAUTH_TOKEN, "[redacted-slack-token]"),
        (&APP_TOKEN, "[redacted-slack-app-token]"),
        (&BEARER, "Bearer [redacted]"),
        (&AUTHORIZATION, "${1}[redacted]"),
        (&TICKET, "${1}[redacted]"),
    ];
    let mut out = text.to_owned();
    for (pattern, replacement) in steps {
        let Some(re) = pattern.as_ref() else {
            return FAIL_CLOSED.to_owned();
        };
        out = re.replace_all(&out, replacement).into_owned();
    }
    goat2_secret_redaction::redact_text_with_replacement(&out, FAIL_CLOSED)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pattern_compiles() {
        for pattern in [
            &ROTATED_TOKEN,
            &OAUTH_TOKEN,
            &APP_TOKEN,
            &BEARER,
            &AUTHORIZATION,
            &TICKET,
        ] {
            assert!(pattern.is_some());
        }
    }

    #[test]
    fn tokens_headers_tickets_and_shared_secrets_never_survive() {
        let raw = "bot xoxb-1-abc app xapp-1-A0-xyz user xoxp-9 legacy xoxo-7 org xoxa-2 \
                   rotated xoxe.xoxp-1-zz Authorization: Bearer xoxb-secret\n \
                   wss://x.slack.com/link/?ticket=abc&app_id=A1 \
                   gh ghp_0123456789abcdefghij key sk-abcdefghijklmnop \
                   aws AKIAIOSFODNN7EXAMPLE url https://u:pass123@example.com/hook";
        let out = redact_slack_tokens(raw);
        for secret in [
            "xoxb-1-abc",
            "xapp-1-A0-xyz",
            "xoxp-9",
            "xoxo-7",
            "xoxa-2",
            "xoxe.xoxp",
            "xoxb-secret",
            "ticket=abc",
            "ghp_0123456789abcdefghij",
            "sk-abcdefghijklmnop",
            "AKIAIOSFODNN7EXAMPLE",
            "pass123",
        ] {
            assert!(!out.contains(secret), "{secret} leaked: {out}");
        }
        assert!(out.contains("[redacted-slack-app-token]"));
        assert!(out.contains("ticket=[redacted]&app_id=A1"));
        assert_eq!(redact_slack_tokens("Bearer abc.def"), "Bearer [redacted]");
    }
}
