//! Codex's provider retries (the `error` notification with `willRetry`) as GOAT's
//! [ProviderFailure] and [ProviderRetry]. GOAT 1 @ 916b5ccc1b2: CodexAdapterV2.ts:4121-4199,
//! CodexRetryProgress.ts:11 (the "N/M" in the message), CodexFailureClass.ts:144
//! (codexRetryFailureClass).
//!
//! Departure from GOAT 1 (CodexFailureClass.ts:38-47, which classes `rateLimitExceeded` and a
//! 429 retry exhaustion as `usage_limit`): only `usageLimitExceeded` is a usage limit. A rate
//! limit (`rateLimitExceeded`, any HTTP 429) is a short-lived provider failure that Codex
//! retries and the host times; it never opens a usage-limit request (goat-si/goat#5084).

use goat2_contracts::{ProviderFailure, ProviderFailureClass, ProviderRetry};
use jiff::tz::TimeZone;
use serde_json::Value;

use crate::protocol::client::TurnError;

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
    "apiKeySpendLimitExceeded",
    "projectSpendLimitExceeded",
    "organizationSpendLimitExceeded",
    "gatewaySpendLimitExceeded",
    "modelNotFound",
    "policyCapacityUnavailable",
    "bioPolicy",
    "inferenceHookDenied",
];

/// Actionable single-writer conflict message when Codex rejects a thread operation with JSON-RPC
/// `-32600` because another client already holds the writer lock on the thread.
const ACTIVE_WRITER_CONFLICT_MESSAGE: &str = "This Codex thread is already open in another client (active writer conflict). Close it in the other client or start a new thread before continuing.";

/// True when a Codex JSON-RPC error is `-32600` reporting an active writer lock conflict on the
/// thread.
pub(crate) fn is_active_writer_conflict(rpc: &crate::protocol::RpcError) -> bool {
    rpc.code == -32600
        && rpc
            .message
            .to_ascii_lowercase()
            .contains("already has an active writer")
}

/// Actionable single-writer conflict message when Codex rejects a thread operation with JSON-RPC
/// `-32600` because another client already holds the writer lock on the thread.
pub(crate) fn active_writer_message(rpc: &crate::protocol::RpcError) -> Option<&'static str> {
    is_active_writer_conflict(rpc).then_some(ACTIVE_WRITER_CONFLICT_MESSAGE)
}

const ARCHIVED_MESSAGE: &str =
    "This conversation is archived in Codex. Unarchive it in Codex, then send your message again.";

const GONE_MESSAGE: &str = "This conversation is no longer in Codex, so it cannot continue here. Start a new thread to go on.";

/// What to do about a session the person archived or deleted in Codex (#7315): Codex refuses to resume
/// or fork it with `-32600`, and unarchiving it here would move the person's file.
pub(crate) fn put_away_message(rpc: &crate::protocol::RpcError) -> Option<&'static str> {
    let message = rpc.message.to_ascii_lowercase();
    if rpc.code != -32600 {
        None
    } else if message.contains("is archived") {
        Some(ARCHIVED_MESSAGE)
    } else if message.contains("no rollout found") {
        Some(GONE_MESSAGE)
    } else {
        None
    }
}

/// True when a `thread/resume` JSON-RPC error represents `ModelProviderError::modelProviderMismatch`
/// (`schema/codex-0.180.0/v2/ModelProviderError.json`). Structured `error.data` takes precedence
/// so policy conflicts (`modelProviderPolicyConflict`) or unconfigured providers
/// (`modelProviderNotConfigured`) fail closed and never trigger an automatic fork.
pub(crate) fn is_model_provider_mismatch(rpc: &crate::protocol::RpcError) -> bool {
    let matches_tag = |tag: &str| {
        tag.eq_ignore_ascii_case("modelProviderMismatch")
            || tag.eq_ignore_ascii_case("model_provider_mismatch")
    };
    if let Some(data) = &rpc.data {
        match data {
            Value::Object(map) => {
                if let Some(kind) = map
                    .get("type")
                    .or_else(|| map.get("code"))
                    .or_else(|| map.get("errorCode"))
                    .and_then(Value::as_str)
                {
                    return matches_tag(kind);
                }
                if map.contains_key("modelProviderMismatch")
                    || map.contains_key("model_provider_mismatch")
                {
                    return true;
                }
                if map.contains_key("modelProviderNotConfigured")
                    || map.contains_key("model_provider_not_configured")
                    || map.contains_key("modelProviderPolicyConflict")
                    || map.contains_key("model_provider_policy_conflict")
                {
                    return false;
                }
            }
            Value::String(tag) => return matches_tag(tag),
            _ => {}
        }
    }
    let lower = rpc.message.to_ascii_lowercase();
    if lower.contains("modelproviderpolicyconflict")
        || lower.contains("model_provider_policy_conflict")
        || lower.contains("modelprovidernotconfigured")
        || lower.contains("model_provider_not_configured")
    {
        return false;
    }
    lower.contains("modelprovidermismatch")
        || lower.contains("model_provider_mismatch")
        || lower.contains("model provider mismatch")
        || lower.contains("provider mismatch")
}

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

pub(crate) fn http_status(info: Option<&Value>) -> Option<u64> {
    let Value::Object(tagged) = info? else {
        return None;
    };
    tagged
        .values()
        .find_map(|inner| inner.get("httpStatusCode").and_then(Value::as_u64))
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

/// True when `error` is a Codex usage limit (`usageLimitExceeded`): the plan's allowance is
/// spent until its reset. A rate limit (`rateLimitExceeded`, HTTP 429) is not one.
pub(crate) fn is_usage_limit(error: &TurnError) -> bool {
    error_code(error.codex_error_info.as_ref()).as_deref() == Some("usageLimitExceeded")
}

/// What `error` says about the account, None when nothing. The reset the caller resolved from the account's
/// own limits wins over one the text names.
pub(crate) fn account_signal(
    error: &TurnError,
    reset_at: Option<&str>,
    now_ms: i64,
) -> Option<goat2_engine_api::AccountSignal> {
    let info = error.codex_error_info.as_ref();
    let status = if error.is_unauthorized() {
        Some(401)
    } else {
        http_status(info).and_then(|s| u16::try_from(s).ok())
    };
    let code = error_code(info);
    let mut signal = goat2_engine_api::AccountSignal::from_error(
        status,
        &[
            code.as_deref().unwrap_or_default(),
            &error.message,
            error.additional_details.as_deref().unwrap_or_default(),
        ],
        // "other" can carry the refusal's own code.
        info.filter(|_| code.as_deref() == Some("other")),
        now_ms,
    )?;
    if let Some(at) = reset_at.and_then(goat2_engine_api::parse_rfc3339_ms) {
        signal.reset_at_ms = Some(at);
    }
    Some(signal)
}

/// True when Codex can no longer use its sign-in: it was refused ([TurnError::is_unauthorized]), or
/// it can not be renewed (`refresh_token_reused`, `invalid_grant` and the like), which Codex files
/// under "other". Any other named failure only quotes such a code, and so does one about an MCP
/// server, whose sign-in is its own.
pub(crate) fn credentials_refused(error: &TurnError) -> bool {
    use goat2_engine_api::AccountErrorCode::CredentialsRevoked;
    if error.is_unauthorized() {
        return true;
    }
    let info = error.codex_error_info.as_ref();
    let unnamed = matches!(error_code(info).as_deref(), None | Some("other"))
        || matches!(http_status(info), Some(400 | 403));
    let about_mcp = [Some(&error.message), error.additional_details.as_ref()]
        .into_iter()
        .flatten()
        .any(|text| text.to_ascii_lowercase().contains("mcp"));
    unnamed
        && !about_mcp
        && account_signal(error, None, 0).is_some_and(|s| s.code == Some(CredentialsRevoked))
}

/// True when `info` is a rate limit: `rateLimitExceeded`, or an upstream HTTP 429.
fn is_rate_limit(code: Option<&str>, info: Option<&Value>) -> bool {
    code == Some("rateLimitExceeded") || http_status(info) == Some(429)
}

/// The text Codex gave for `error`: its details when it has any, else its message.
pub(crate) fn error_text(error: &TurnError) -> &str {
    error
        .additional_details
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .unwrap_or(&error.message)
}

/// The reset a usage-limit `error` names in its text (details first, then message), read in
/// `zone` (the Codex process's) at `now_ms`.
pub(crate) fn text_reset_at(error: &TurnError, now_ms: i64, zone: &TimeZone) -> Option<String> {
    error
        .additional_details
        .as_deref()
        .and_then(|d| crate::reset_text::message_reset_at_in(d, now_ms, zone))
        .or_else(|| crate::reset_text::message_reset_at_in(&error.message, now_ms, zone))
}

/// The class of a failure Codex is still retrying (v1 codexRetryFailureClass, minus rate
/// limits): a usage limit, a rate limit (a provider error), a refused entitlement, a connection
/// (HTTP or response stream) or the provider.
pub(crate) fn class(
    code: Option<&str>,
    info: Option<&Value>,
    message: &str,
) -> ProviderFailureClass {
    if code == Some("usageLimitExceeded") {
        return ProviderFailureClass::UsageLimit;
    }
    if is_rate_limit(code, info) {
        return ProviderFailureClass::ProviderError;
    }
    if matches!(code, Some("bioPolicy" | "inferenceHookDenied"))
        || http_status(info) == Some(403)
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
/// for the turn, counted on when the message names none. A usage limit carries the reset its
/// text names (read in the Codex process's `zone` at `now_ms`; the caller prefers the account's
/// rate-limit snapshot); a retry whose text names its wait ("try again in 6.5s") carries it.
pub(crate) fn retry(
    error: &TurnError,
    previous: Option<u32>,
    now_ms: i64,
    zone: &TimeZone,
) -> (ProviderFailure, ProviderRetry) {
    let code = error_code(error.codex_error_info.as_ref());
    let class = class(
        code.as_deref(),
        error.codex_error_info.as_ref(),
        &error.message,
    );
    let reset_at = (class == ProviderFailureClass::UsageLimit)
        .then(|| text_reset_at(error, now_ms, zone))
        .flatten()
        .map(Some);
    let retry_delay_ms = error
        .additional_details
        .as_deref()
        .and_then(crate::reset_text::message_retry_delay_ms)
        .or_else(|| crate::reset_text::message_retry_delay_ms(&error.message));
    let failure = ProviderFailure {
        class,
        message: error_text(error).to_owned(),
        code,
        retryable: Some(true),
        reset_at,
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
            retry_delay_ms,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
            0,
            &TimeZone::UTC,
        );
        assert_eq!(failure.class, ProviderFailureClass::TransportError);
        assert_eq!(failure.code.as_deref(), Some("responseStreamDisconnected"));
        assert_eq!((retry.attempt, retry.max_attempts), (2, Some(5)));
    }

    #[test]
    fn limits_refusals_and_other_errors_are_classed_as_v1_does() {
        let class_of = |message: &str, info: Value| {
            retry(&err(message, info), None, 0, &TimeZone::UTC).0.class
        };
        assert_eq!(
            class_of("x", json!("usageLimitExceeded")),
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
    fn a_failed_turn_says_what_happened_to_the_account() {
        use goat2_engine_api::AccountErrorCode as C;
        let read = |e: &TurnError, reset: Option<&str>| account_signal(e, reset, 0);
        let limit = read(
            &err(
                "You hit your limit. Try again in 2 hours",
                json!("usageLimitExceeded"),
            ),
            Some("1970-01-01T01:00:00Z"),
        )
        .unwrap();
        assert_eq!(limit.code, Some(C::UsageLimit));
        assert_eq!(
            limit.reset_at_ms,
            Some(3_600_000),
            "the account's own reset wins"
        );
        let refused = read(&err("x", json!("unauthorized")), None).unwrap();
        assert_eq!(refused.http_status, Some(401));
        let spend = read(&err("x", json!("projectSpendLimitExceeded")), None).unwrap();
        assert_eq!(spend.code, Some(C::SpendLimit));
        let revoked = read(&err("refresh_token_reused", json!("other")), None).unwrap();
        assert_eq!(revoked.code, Some(C::CredentialsRevoked));
        assert_eq!(
            read(&err("stream closed", json!("serverOverloaded")), None),
            None
        );
    }

    /// Only `usageLimitExceeded` is a usage limit: a rate limit (`rateLimitExceeded`, any HTTP
    /// 429) is a transient provider failure Codex retries, never a usage limit (GOAT 1 classed
    /// both as `usage_limit`, CodexFailureClass.ts:38-47).
    #[test]
    fn a_rate_limit_is_a_retryable_provider_error_and_not_a_usage_limit() {
        for info in [
            json!("rateLimitExceeded"),
            json!({"httpConnectionFailed": {"httpStatusCode": 429}}),
            json!({"responseStreamConnectionFailed": {"httpStatusCode": 429}}),
            json!({"responseTooManyFailedAttempts": {"httpStatusCode": 429}}),
        ] {
            let e = err("rate_limit_exceeded", info.clone());
            let (failure, _) = retry(&e, None, 0, &TimeZone::UTC);
            assert_eq!(failure.class, ProviderFailureClass::ProviderError, "{info}");
            assert_eq!(failure.retryable, Some(true), "{info}");
            assert_eq!(failure.reset_at, None, "{info}");
            assert!(!is_usage_limit(&e), "{info}");
        }
        assert_eq!(
            retry(
                &err("x", json!("rateLimitExceeded")),
                None,
                0,
                &TimeZone::UTC
            )
            .0
            .code
            .as_deref(),
            Some("rateLimitExceeded")
        );
        assert!(is_usage_limit(&err("x", json!("usageLimitExceeded"))));
    }

    #[test]
    fn a_usage_limit_retry_carries_the_reset_its_text_names() {
        // 2026-11-07T03:00:00Z, read in the Codex process's zone (GOAT 1 codexMessageResetAt.test.ts).
        let failed_at = 1_794_020_400_000;
        let dhaka = TimeZone::get("Asia/Dhaka").unwrap();
        let mut e = err("x", json!("usageLimitExceeded"));
        e.additional_details = Some("You've hit your usage limit. Try again at 3:37 PM.".into());
        let (failure, _) = retry(&e, None, failed_at, &dhaka);
        assert_eq!(
            failure.reset_at,
            Some(Some("2026-11-07T09:38:00.000Z".into()))
        );
        // A rate limit's text is never read as a usage-limit reset.
        let mut e = err("x", json!("rateLimitExceeded"));
        e.additional_details = Some("Try again at 3:37 PM.".into());
        assert_eq!(retry(&e, None, failed_at, &dhaka).0.reset_at, None);
    }

    #[test]
    fn a_rate_limit_retry_carries_the_wait_its_text_names() {
        let mut e = err("Reconnecting... 1/5", json!("rateLimitExceeded"));
        e.additional_details = Some("Rate limit reached. Please try again in 6.48s.".into());
        let (_, r) = retry(&e, None, 0, &TimeZone::UTC);
        assert_eq!(r.retry_delay_ms, Some(6_480));
        let (_, r) = retry(
            &err("Reconnecting... 1/5", json!("serverOverloaded")),
            None,
            0,
            &TimeZone::UTC,
        );
        assert_eq!(r.retry_delay_ms, None);
    }

    #[test]
    fn without_a_count_the_attempt_counts_on_and_details_win() {
        let mut e = err("Reconnecting...", json!("serverOverloaded"));
        e.additional_details = Some("  upstream overloaded ".into());
        let (failure, r) = retry(&e, Some(3), 0, &TimeZone::UTC);
        assert_eq!(failure.message, "upstream overloaded");
        assert_eq!((r.attempt, r.max_attempts), (4, None));
    }

    #[test]
    fn a_code_this_build_does_not_know_never_leaves_the_driver() {
        let secret = "sk-proj-SECRETSECRETSECRET";
        let (failure, _) = retry(
            &err("Reconnecting... 1/5", json!(secret)),
            None,
            0,
            &TimeZone::UTC,
        );
        assert_eq!(failure.code, None);
        let (failure, _) = retry(
            &err("x", json!({secret: {"httpStatusCode": 502}})),
            None,
            0,
            &TimeZone::UTC,
        );
        assert_eq!(failure.code, None);
        assert!(!format!("{failure:?}").contains("SECRET"));
    }

    #[test]
    fn newer_error_info_codes_are_preserved_and_classified() {
        for code in [
            "apiKeySpendLimitExceeded",
            "projectSpendLimitExceeded",
            "organizationSpendLimitExceeded",
            "gatewaySpendLimitExceeded",
            "modelNotFound",
            "policyCapacityUnavailable",
            "bioPolicy",
            "inferenceHookDenied",
        ] {
            let (failure, _) = retry(&err("err", json!(code)), None, 0, &TimeZone::UTC);
            assert_eq!(failure.code.as_deref(), Some(code));
            if matches!(code, "bioPolicy" | "inferenceHookDenied") {
                assert_eq!(failure.class, ProviderFailureClass::PermissionError);
            } else {
                assert_eq!(failure.class, ProviderFailureClass::ProviderError);
            }
        }
    }

    #[test]
    fn progress_reads_only_a_whole_count() {
        assert_eq!(progress("retry 3/10 in a moment"), Some((3, 10)));
        assert_eq!(progress("retry 3 / 10"), Some((3, 10)));
        assert_eq!(progress("v1.2/3x"), None);
        assert_eq!(progress("0/5"), None);
        assert_eq!(progress("no count"), None);
    }

    #[test]
    fn active_writer_conflict_matches_only_32600_active_writer_errors() {
        let hit = crate::protocol::RpcError {
            code: -32600,
            message: "thread thr-1 Already Has An Active Writer".into(),
            data: None,
        };
        assert!(is_active_writer_conflict(&hit));
        let msg = active_writer_message(&hit).expect("actionable conflict message");
        assert!(msg.contains("another client") && msg.contains("active writer"));

        let wrong_code = crate::protocol::RpcError {
            code: -32602,
            message: "thread thr-1 already has an active writer".into(),
            data: None,
        };
        assert!(!is_active_writer_conflict(&wrong_code));
        assert!(active_writer_message(&wrong_code).is_none());

        let other_32600 = crate::protocol::RpcError {
            code: -32600,
            message: "invalid params".into(),
            data: None,
        };
        assert!(!is_active_writer_conflict(&other_32600));
        assert!(active_writer_message(&other_32600).is_none());
    }

    #[test]
    fn model_provider_mismatch_matches_unstructured_provider_mismatch_unless_excluded() {
        let unstructured = crate::protocol::RpcError {
            code: -32600,
            message: "Cannot resume rollout: provider mismatch (openai vs azure)".into(),
            data: None,
        };
        assert!(is_model_provider_mismatch(&unstructured));

        let structured_policy = crate::protocol::RpcError {
            code: -32600,
            message: "provider mismatch".into(),
            data: Some(json!({ "type": "modelProviderPolicyConflict" })),
        };
        assert!(!is_model_provider_mismatch(&structured_policy));

        let tagged_policy = crate::protocol::RpcError {
            code: -32600,
            message: "provider mismatch".into(),
            data: Some(json!({ "model_provider_policy_conflict": {} })),
        };
        assert!(!is_model_provider_mismatch(&tagged_policy));

        let unstructured_policy = crate::protocol::RpcError {
            code: -32600,
            message: "modelProviderPolicyConflict: provider mismatch".into(),
            data: None,
        };
        assert!(!is_model_provider_mismatch(&unstructured_policy));
    }
}
