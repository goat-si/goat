//! The quota stop that agy writes as an ordinary answer (#7517). agy 1.6.4 sends an error step as a
//! message of its own, "\n⚠ {error}\n", and then ends the prompt with end_turn. Nothing else on the
//! wire marks it. A model's reply has no such lines around it, so one that quotes or repeats the
//! notice stays an answer.

use goat2_engine_api::{AccountSignal, now_ms, rfc3339_ms};
use serde_json::json;

use crate::flavor::PromptError;

/// Longer than any notice.
const MAX_NOTICE_BYTES: usize = 512;

/// The limits of an account for which agy 1.6.4 stops at once instead of trying again.
pub(super) const LIMITS: &[&str] = &[
    "individual quota reached",
    "third-party quota reached",
    "5-hour usage limit reached",
    "5-hour third-party usage limit reached",
];

/// The message for the person and the stated reset, when answer is only agy's quota stop. answer is
/// the whole message as it came, with its line breaks.
pub(crate) fn usage_limit(answer: &str) -> Option<(String, Option<String>)> {
    let text = answer.strip_prefix("\n\u{26a0} ")?.strip_suffix('\n')?;
    if !is_quota_notice(text) && !is_api_quota_error(text) {
        return None;
    }
    let reset_at = AccountSignal::from_error(None, &[text], None, now_ms())
        .and_then(|signal| signal.reset_at_ms)
        .map(rfc3339_ms);
    let error = PromptError {
        code: 429,
        message: text.to_owned(),
        data: reset_at.map(|at| json!({ "quotaResetTimeStamp": at })),
    };
    let plan = super::classify_prompt_error(&error)?;
    // A model without capacity comes with the same status, and is no limit of the account.
    if !matches!(
        plan.failure,
        super::AntigravityMidTurnFailure::QuotaExhausted { .. }
    ) {
        return None;
    }
    Some((plan.user_message?, plan.usage_limit_reset_at))
}

/// The message for the person when answer is only agy's notice of a failure of Google's service
/// ([super::service_failures]), whose prompt then ends as if it were done.
pub(crate) fn service_failure(answer: &str) -> Option<String> {
    let text = answer.strip_prefix("\n\u{26a0} ")?.strip_suffix('\n')?;
    let is_error = text.starts_with("RESOURCE_EXHAUSTED (code 429): ")
        || (text.starts_with("agent executor error: ")
            && text.contains(", Message: ")
            && text.contains(", Status: "));
    if !is_error {
        return None;
    }
    super::service_failures::notice_message(text)
}

/// What an account signed in with Google gets: the limit, and only the sentences known to follow it.
fn is_quota_notice(text: &str) -> bool {
    if text.len() > MAX_NOTICE_BYTES {
        return false;
    }
    let lower = text.to_ascii_lowercase();
    let Some(rest) = LIMITS.iter().find_map(|limit| lower.strip_prefix(limit)) else {
        return false;
    };
    rest.split(". ")
        .map(|sentence| sentence.trim().trim_matches('.'))
        .all(|sentence| {
            sentence.is_empty()
                || sentence == "please upgrade your subscription to increase your limits"
                || sentence.strip_prefix("resets in ").is_some_and(is_duration)
        })
}

/// The API's error as it is: what an account with an API key gets, and, in GOAT 1's reader of these
/// steps, what agy 1.5 wrote for an account signed in with Google.
fn is_api_quota_error(text: &str) -> bool {
    text.starts_with("RESOURCE_EXHAUSTED (code 429): ")
        || (text.starts_with("agent executor error: ")
            && text.contains("Error 429, Message: ")
            && text.contains(", Status: RESOURCE_EXHAUSTED"))
}

/// "2h53m16s", "3 days", "about 128 h".
fn is_duration(text: &str) -> bool {
    const UNITS: &[&str] = &[
        "d", "day", "days", "h", "hour", "hours", "m", "min", "mins", "minute", "minutes", "s",
        "sec", "secs", "second", "seconds", "and",
    ];
    let text = text.strip_prefix("about ").unwrap_or(text);
    text.starts_with(|c: char| c.is_ascii_digit())
        && text
            .split(|c: char| c.is_ascii_digit() || c == ' ')
            .all(|word| word.is_empty() || UNITS.contains(&word))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same words in a reply of the model are an answer.
    #[test]
    fn only_an_error_step_is_a_failure_of_the_service() {
        let error = "agent executor error: Error 503, Message: Overloaded., Status: UNAVAILABLE";
        assert!(service_failure(&format!("\n\u{26a0} {error}\n")).is_some());
        // The notice is in the thread already; its text can hold a secret only the session knows.
        let quoted = "\n\u{26a0} agent executor error: Error 503, Message: x509: certificate has expired for opaque-value-7788, Status: UNAVAILABLE\n";
        let message = service_failure(quoted).expect("a certificate failure");
        assert!(!message.contains("opaque-value-7788"), "{message}");
        for reply in [
            error.to_owned(),
            format!("\u{26a0} {error}\n"),
            "\n\u{26a0} The model is overloaded.\n".to_owned(),
            "\n\u{26a0} agent executor error: Error 500, Message: Internal., Status: INTERNAL\n"
                .to_owned(),
        ] {
            assert_eq!(service_failure(&reply), None, "{reply:?}");
        }
    }

    #[test]
    fn only_an_error_step_with_nothing_but_the_limit_is_a_limit() {
        for text in [
            "Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 2h52m9s.",
            "Individual quota reached.",
            "Third-party quota reached. Resets in 3 days",
            "5-hour usage limit reached. Resets in 2h.",
            "5-hour third-party usage limit reached. Resets in 2h.",
            "RESOURCE_EXHAUSTED (code 429): Individual quota reached. Resets in 4m42s.",
            "agent executor error: generating and executing: Error 429, Message: You exceeded your current quota, please check your plan and billing details., Status: RESOURCE_EXHAUSTED, Details: []",
        ] {
            let (message, reset_at) =
                usage_limit(&format!("\n⚠ {text}\n")).unwrap_or_else(|| panic!("{text}"));
            assert!(message.contains("quota"), "{message}");
            assert_eq!(reset_at.is_some(), text.contains("Resets in"), "{text}");
            // The same words in a reply of the model.
            for reply in [
                text.to_owned(),
                format!("⚠ {text}"),
                format!("⚠ {text}\n"),
                format!("\n⚠ {text}"),
                format!("\n> ⚠ {text}\n"),
            ] {
                assert_eq!(usage_limit(&reply), None, "{reply:?}");
            }
        }
        for text in [
            "",
            "Individual quota reached for the test account.",
            "Individual quota reached. Resets in 2h, so I stopped.",
            "Individual quota reached. Resets in 2h. I fixed the parser for it.",
            "Disk quota reached. Resets in 2h.",
            "Agent execution terminated due to error.",
            "agent executor error: generating and executing: Error 503, Message: Overloaded., Status: UNAVAILABLE, Details: []",
        ] {
            assert_eq!(usage_limit(&format!("\n⚠ {text}\n")), None, "{text}");
        }
    }
}
