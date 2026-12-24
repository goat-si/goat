//! OpenCode retrying a request the account cannot pay for.
//!
//! OpenCode waits and tries again on its own. The host ends such a turn at once, so it has to hear
//! about the retry. Only HTTP 402 or an exact billing or quota code counts, never the text: a rate
//! limit often mentions payment and lifts by itself.

use goat2_contracts::{ProviderFailure, ProviderFailureClass, ProviderRetry};
use serde_json::Value;

use super::failures::{FailureCategory, safe_failure};
use crate::seam::Sink;

/// Codes of the providers behind OpenCode that name an unpaid account or an exhausted quota.
/// `account_rate_limit` and `free_tier_limit` are left out: both reset.
const BILLING_CODES: [&str; 7] = [
    "billing_error",
    "billing_not_active",
    "billing_required",
    "credit_balance_exhausted",
    "insufficient_credits",
    "insufficient_quota",
    "payment_required",
];

/// Tells the host about such a retry.
pub(crate) fn report(sink: &dyn Sink, turn_id: &str, status: &Value, event: &Value) {
    if let Some((failure, retry)) = billing_retry(status, event) {
        sink.provider_retry(turn_id, failure, retry);
    }
}

/// The failure and attempt of a retry `status` (or error) that no retry can fix. `event` may count the
/// attempts beside it.
fn billing_retry(status: &Value, event: &Value) -> Option<(ProviderFailure, ProviderRetry)> {
    let objects = || {
        [
            Some(status),
            status.get("error"),
            status.get("data"),
            status.pointer("/error/data"),
        ]
        .into_iter()
        .flatten()
    };
    let named = objects()
        .flat_map(|object| ["code", "type", "errorType"].map(|key| object.get(key)))
        .flatten()
        .filter_map(Value::as_str)
        .find_map(|code| {
            BILLING_CODES
                .into_iter()
                .find(|known| known.eq_ignore_ascii_case(code.trim()))
        });
    let unpaid = || {
        objects()
            .flat_map(|object| ["statusCode", "status"].map(|key| object.get(key)))
            .flatten()
            .any(|code| code.as_u64() == Some(402))
            .then_some("payment_required")
    };
    let code = named.or_else(unpaid)?;
    let attempt = status
        .get("attempt")
        .or_else(|| event.get("attempt"))
        .and_then(Value::as_u64)
        .and_then(|attempt| u32::try_from(attempt).ok())
        .unwrap_or(1)
        .max(1);
    Some((
        ProviderFailure {
            class: ProviderFailureClass::ProviderError,
            message: safe_failure("OpenCode", FailureCategory::Billing).0,
            code: Some(code.to_owned()),
            retryable: Some(false),
            reset_at: None,
            log: None,
        },
        ProviderRetry {
            attempt,
            max_attempts: None,
            retry_delay_ms: None,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_402_or_an_exact_code_is_a_billing_retry() {
        for (status, code) in [
            (json!({"statusCode": 402, "attempt": 3}), "payment_required"),
            (
                json!({"error": {"type": "error", "code": "insufficient_quota"}, "statusCode": 429}),
                "insufficient_quota",
            ),
            (
                json!({"type": "retry", "error": {"data": {"code": "Billing_Error"}}}),
                "billing_error",
            ),
        ] {
            let (failure, retry) = billing_retry(&status, &Value::Null).unwrap();
            assert_eq!(failure.code.as_deref(), Some(code));
            assert_eq!(failure.retryable, Some(false));
            assert_eq!(
                u64::from(retry.attempt),
                status["attempt"].as_u64().unwrap_or(1)
            );
        }
        for status in [
            json!({"statusCode": 429}),
            json!({"code": "account_rate_limit"}),
            json!({"code": "free_tier_limit", "statusCode": 429}),
            json!({"message": "Rate limit reached. Add a payment method to raise it."}),
            json!({"message": "insufficient_quota"}),
            json!(null),
        ] {
            assert_eq!(billing_retry(&status, &Value::Null), None, "{status}");
        }
    }
}
