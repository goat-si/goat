//! Codex's provider retries (the `error` notification with `willRetry`) as GOAT's
//! [ProviderFailure] and [ProviderRetry]. GOAT 1 @ 916b5ccc1b2: CodexAdapterV2.ts:4121-4199,
//! CodexRetryProgress.ts:11 (the "N/M" in the message), CodexFailureClass.ts:144
//! (codexRetryFailureClass).

use goat2_contracts::{ProviderFailure, ProviderFailureClass, ProviderRetry};
use serde_json::Value;

use crate::protocol::client::TurnError;

pub(crate) fn timezone(name: &str) -> Option<jiff::tz::TimeZone> {
    jiff::tz::TimeZone::get(name.strip_prefix(':').unwrap_or(name)).ok()
}

pub(crate) fn message_reset(
    message: &str,
    failed_ms: i64,
    zone: &jiff::tz::TimeZone,
) -> Option<String> {
    let mut matches = message
        .match_indices("Try again at ")
        .chain(message.match_indices("try again at "));
    let (index, prefix) = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    let text = message[index + prefix.len()..].split_once('.')?.0;
    let parts: Vec<_> = text.split(' ').collect();
    let failed = jiff::Timestamp::from_millisecond(failed_ms).ok()?;
    let today = failed.to_zoned(zone.clone()).date();
    let (year, month, day, time, meridiem) = match parts.as_slice() {
        [time, meridiem] => (today.year(), today.month(), today.day(), *time, *meridiem),
        [month, day, year, time, meridiem] => {
            let month = [
                "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
            ]
            .iter()
            .position(|m| m == month)? as i8
                + 1;
            let day = day.strip_suffix(',')?;
            let day = ["st", "nd", "rd", "th"]
                .iter()
                .find_map(|suffix| day.strip_suffix(suffix))?;
            if day.is_empty()
                || day.len() > 2
                || !day.bytes().all(|b| b.is_ascii_digit())
                || year.len() != 4
                || !year.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            (
                year.parse().ok()?,
                month,
                day.parse().ok()?,
                *time,
                *meridiem,
            )
        }
        _ => return None,
    };
    let (hour, minute) = time.split_once(':')?;
    if hour.is_empty()
        || hour.len() > 2
        || minute.len() != 2
        || !hour.bytes().all(|b| b.is_ascii_digit())
        || !minute.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let hour: i8 = hour.parse().ok()?;
    let minute: i8 = minute.parse().ok()?;
    if !(1..=12).contains(&hour) || minute > 59 {
        return None;
    }
    let hour = hour % 12
        + match meridiem {
            "AM" => 0,
            "PM" => 12,
            _ => return None,
        };
    let local = jiff::civil::DateTime::new(year, month, day, hour, minute, 0, 0).ok()?;
    let ambiguous = zone.to_ambiguous_timestamp(local);
    if matches!(ambiguous.offset(), jiff::tz::AmbiguousOffset::Gap { .. }) {
        return None;
    }
    let reset = ambiguous
        .later()
        .ok()?
        .checked_add(std::time::Duration::from_secs(60))
        .ok()?;
    if reset <= failed {
        return None;
    }
    Some(format!("{}.000Z", reset.to_string().strip_suffix('Z')?))
}

/// The CodexErrorInfo codes this build knows (codex app-server ServerNotification
/// CodexErrorInfo, as v1's generated schema.gen.ts). Only these leave the driver: the code is
/// provider text, shown on the card and kept in the log, so an unknown one is dropped, never
/// passed on.
const KNOWN_CODES: &[&str] = &[
    "contextWindowExceeded",
    "sessionBudgetExceeded",
    "usageLimitExceeded",
    "rateLimitExceeded",
    "flexUnavailable",
    "serverOverloaded",
    "cyberPolicy",
    "misalignmentPolicyViolation",
    "tooManyDenials",
    "internalServerError",
    "unauthorized",
    "badRequest",
    "threadRollbackFailed",
    "sandboxError",
    "other",
    "httpConnectionFailed",
    "responseStreamConnectionFailed",
    "responseStreamDisconnected",
    "responseTooManyFailedAttempts",
    "activeTurnNotSteerable",
];

/// CodexErrorInfo's code: a string, or the one key of a tagged object
/// (`{"httpConnectionFailed": {"httpStatusCode": 502}}`), when it is one this build knows.
pub(crate) fn error_code(info: Option<&Value>) -> Option<String> {
    let code = match info? {
        Value::String(code) => code.as_str(),
        Value::Object(tagged) => tagged.keys().next()?.as_str(),
        _ => return None,
    };
    KNOWN_CODES.contains(&code).then(|| code.to_owned())
}

fn http_status(info: Option<&Value>) -> Option<u64> {
    let Value::Object(tagged) = info? else {
        return None;
    };
    tagged
        .values()
        .find_map(|inner| inner.get("httpStatusCode").and_then(Value::as_u64))
}

/// GOAT 1 treats an exhausted retry with HTTP 429 as a terminal usage limit.
pub(crate) fn terminal_usage_limit(error: &TurnError) -> bool {
    let code = error_code(error.codex_error_info.as_ref());
    sharing_limit_code(error).is_some()
        || matches!(
            code.as_deref(),
            Some("usageLimitExceeded" | "rateLimitExceeded")
        )
        || (code.as_deref() == Some("responseTooManyFailedAttempts")
            && http_status(error.codex_error_info.as_ref()) == Some(429))
}

/// Sharing caps are not described by the ordinary account allowance (GOAT 1
/// CodexManagedErrors.ts and CodexManagedFailure.ts at 916b5ccc1b2).
pub(crate) fn sharing_limit_code(error: &TurnError) -> Option<&'static str> {
    const CODES: [&str; 2] = [
        "subscription_sharing_usage_limit_exceeded",
        "subscription_sharing_workplace_individual_usage_limit_exceeded",
    ];
    for text in std::iter::once(error.message.as_str()).chain(error.additional_details.as_deref()) {
        if text.contains("has reached their Subscription Sharing usage limit") {
            return Some(CODES[0]);
        }
        let value = serde_json::from_str::<Value>(text).unwrap_or(Value::String(text.to_owned()));
        let value = value.get("error").unwrap_or(&value);
        let code = value
            .get("code")
            .and_then(Value::as_str)
            .or_else(|| value.as_str());
        if let Some(code) = CODES.into_iter().find(|candidate| Some(*candidate) == code) {
            return Some(code);
        }
    }
    None
}

/// "attempt/max" anywhere in Codex's message ("Reconnecting... 2/5").
pub(crate) fn progress(message: &str) -> Option<(u32, u32)> {
    let bytes = message.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() || (i > 0 && bytes[i - 1].is_ascii_alphanumeric()) {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let first = &message[start..i];
        let mut j = i;
        while j < bytes.len() && bytes[j] == b' ' {
            j += 1;
        }
        if j < bytes.len() && bytes[j] == b'/' {
            j += 1;
            while j < bytes.len() && bytes[j] == b' ' {
                j += 1;
            }
            let second_start = j;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            let ends_word = j == bytes.len() || !bytes[j].is_ascii_alphanumeric();
            if j > second_start
                && ends_word
                && let (Ok(attempt), Ok(max)) = (
                    first.parse::<u32>(),
                    message[second_start..j].parse::<u32>(),
                )
                && attempt >= 1
                && max >= 1
            {
                return Some((attempt, max));
            }
        }
    }
    None
}

/// The class of a failure Codex is still retrying (v1 codexRetryFailureClass): a usage or rate
/// limit, a refused entitlement, a connection (HTTP or response stream) or the provider.
fn class(code: Option<&str>, info: Option<&Value>, message: &str) -> ProviderFailureClass {
    if matches!(code, Some("usageLimitExceeded" | "rateLimitExceeded"))
        || http_status(info) == Some(429)
    {
        return ProviderFailureClass::UsageLimit;
    }
    if http_status(info) == Some(403)
        || message.contains("MODEL_NOT_IN_PLAN")
        || message.contains("403 Forbidden")
        || message.contains("Provider error 403")
    {
        return ProviderFailureClass::PermissionError;
    }
    if code.is_some_and(|c| c.starts_with("http") || c.starts_with("responseStream")) {
        return ProviderFailureClass::TransportError;
    }
    ProviderFailureClass::ProviderError
}

/// The failure and attempt of one Codex retry notification. `previous` is the last attempt seen
/// for the turn, counted on when the message names none.
pub(crate) fn retry(error: &TurnError, previous: Option<u32>) -> (ProviderFailure, ProviderRetry) {
    let code = error_code(error.codex_error_info.as_ref());
    let details = error
        .additional_details
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty());
    let failure = ProviderFailure {
        class: class(
            code.as_deref(),
            error.codex_error_info.as_ref(),
            &error.message,
        ),
        message: details.unwrap_or(&error.message).to_owned(),
        code,
        retryable: Some(true),
        reset_at: None,
        log: None,
    };
    let (attempt, max_attempts) = match progress(&error.message) {
        Some((attempt, max)) => (attempt, Some(max)),
        None => (previous.unwrap_or(0).saturating_add(1), None),
    };
    (
        failure,
        ProviderRetry {
            attempt,
            max_attempts,
            retry_delay_ms: None,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn message_reset_parses_local_dates_and_rejects_invalid_times() {
        let zone = jiff::tz::TimeZone::get("America/New_York").unwrap();
        let failed = "2026-11-01T04:00:00Z"
            .parse::<jiff::Timestamp>()
            .unwrap()
            .as_millisecond();
        assert_eq!(
            message_reset("Try again at 1:30 AM.", failed, &zone).as_deref(),
            Some("2026-11-01T06:31:00.000Z")
        );
        assert_eq!(
            message_reset("try again at Nov 11th, 2026 3:37 PM.", failed, &zone).as_deref(),
            Some("2026-11-11T20:38:00.000Z")
        );
        assert_eq!(
            message_reset("Try again at Feb 30th, 2027 3:37 PM.", failed, &zone),
            None
        );
        assert_eq!(message_reset("Try again at 13:37 PM.", failed, &zone), None);
        assert_eq!(
            message_reset("Try again at Mar 14th, 2027 2:30 AM.", failed, &zone),
            None
        );
        assert_eq!(message_reset("Try again at 0:00 AM.", failed, &zone), None);
        assert_eq!(message_reset("Try again at 12:99 PM.", failed, &zone), None);
        assert_eq!(
            message_reset("Try again at Nov 1st, 2025 1:30 AM.", failed, &zone),
            None
        );
        assert_eq!(
            message_reset("Try again at 1:30 AM. Try again at 2:30 AM.", failed, &zone),
            None
        );
        assert!(timezone("Not/A_Zone").is_none());
    }

    fn err(message: &str, info: Value) -> TurnError {
        TurnError {
            message: message.into(),
            additional_details: None,
            codex_error_info: Some(info),
        }
    }

    #[test]
    fn a_reconnect_is_a_connection_retry_with_its_attempt() {
        let (failure, retry) = retry(
            &err(
                "Reconnecting... 2/5 (stream disconnected before completion)",
                json!({"responseStreamDisconnected": {"httpStatusCode": null}}),
            ),
            None,
        );
        assert_eq!(failure.class, ProviderFailureClass::TransportError);
        assert_eq!(failure.code.as_deref(), Some("responseStreamDisconnected"));
        assert_eq!((retry.attempt, retry.max_attempts), (2, Some(5)));
    }

    #[test]
    fn limits_refusals_and_other_errors_are_classed_as_v1_does() {
        let class_of = |message: &str, info: Value| retry(&err(message, info), None).0.class;
        assert_eq!(
            class_of("x", json!("usageLimitExceeded")),
            ProviderFailureClass::UsageLimit
        );
        assert_eq!(
            class_of(
                "x",
                json!({"httpConnectionFailed": {"httpStatusCode": 429}})
            ),
            ProviderFailureClass::UsageLimit
        );
        assert_eq!(
            class_of("Provider error 403: MODEL_NOT_IN_PLAN", json!("other")),
            ProviderFailureClass::PermissionError
        );
        assert_eq!(
            class_of("x", json!("internalServerError")),
            ProviderFailureClass::ProviderError
        );
        assert_eq!(
            class_of(
                "x",
                json!({"httpConnectionFailed": {"httpStatusCode": 502}})
            ),
            ProviderFailureClass::TransportError
        );
    }

    #[test]
    fn without_a_count_the_attempt_counts_on_and_details_win() {
        let mut e = err("Reconnecting...", json!("serverOverloaded"));
        e.additional_details = Some("  upstream overloaded ".into());
        let (failure, r) = retry(&e, Some(3));
        assert_eq!(failure.message, "upstream overloaded");
        assert_eq!((r.attempt, r.max_attempts), (4, None));
    }

    #[test]
    fn a_code_this_build_does_not_know_never_leaves_the_driver() {
        let secret = "sk-proj-SECRETSECRETSECRET";
        let (failure, _) = retry(&err("Reconnecting... 1/5", json!(secret)), None);
        assert_eq!(failure.code, None);
        let (failure, _) = retry(&err("x", json!({secret: {"httpStatusCode": 502}})), None);
        assert_eq!(failure.code, None);
        assert!(!format!("{failure:?}").contains("SECRET"));
    }

    #[test]
    fn progress_reads_only_a_whole_count() {
        assert_eq!(progress("retry 3/10 in a moment"), Some((3, 10)));
        assert_eq!(progress("retry 3 / 10"), Some((3, 10)));
        assert_eq!(progress("v1.2/3x"), None);
        assert_eq!(progress("0/5"), None);
        assert_eq!(progress("no count"), None);
    }
}
