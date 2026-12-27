//! The quota stop that agy writes as an ordinary answer (#7517): the prompt ends with end_turn and
//! its last message is only the notice. Any other text in that message makes it a normal answer, so
//! one that quotes the notice stays one.

use goat2_engine_api::{AccountSignal, now_ms, rfc3339_ms};
use serde_json::json;

use crate::flavor::PromptError;

/// Longer than any notice.
const MAX_BYTES: usize = 512;

/// The message for the person and the stated reset, when answer is only agy's quota notice.
pub(crate) fn usage_limit(answer: &str) -> Option<(String, Option<String>)> {
    if !is_quota_notice(answer) {
        return None;
    }
    let reset_at = AccountSignal::from_error(None, &[answer], None, now_ms())
        .and_then(|signal| signal.reset_at_ms)
        .map(rfc3339_ms);
    let error = PromptError {
        code: 429,
        message: answer.to_owned(),
        data: reset_at.map(|at| json!({ "quotaResetTimeStamp": at })),
    };
    let plan = super::classify_prompt_error(&error)?;
    Some((plan.user_message?, plan.usage_limit_reset_at))
}

fn is_quota_notice(answer: &str) -> bool {
    if answer.len() > MAX_BYTES {
        return false;
    }
    let lower = answer.trim().to_ascii_lowercase();
    let Some(text) = lower.strip_prefix('\u{26a0}') else {
        return false;
    };
    // The sign can carry the selector that shows it as an emoji.
    let text = text.trim_start_matches('\u{fe0f}').trim_start();
    let Some(rest) = text.strip_prefix("individual quota reached") else {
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

    #[test]
    fn only_the_whole_notice_is_a_limit() {
        for text in [
            "⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 2h52m9s.",
            "⚠️ Individual quota reached. Resets in 3 days",
            "\n⚠ Individual quota reached.\n",
        ] {
            let (message, reset_at) = usage_limit(text).unwrap_or_else(|| panic!("{text}"));
            assert!(message.contains("quota"), "{message}");
            assert_eq!(reset_at.is_some(), text.contains("Resets in"), "{text}");
        }
        for text in [
            "",
            "⚠",
            "Individual quota reached.",
            "> ⚠ Individual quota reached.",
            "⚠ Individual quota reached for the test account.",
            "⚠ Individual quota reached. Resets in 2h, so I stopped.",
            "⚠ Individual quota reached. Resets in 2h. I fixed the parser for it.",
            "⚠ Disk quota reached. Resets in 2h.",
        ] {
            assert_eq!(usage_limit(text), None, "{text}");
        }
    }
}
