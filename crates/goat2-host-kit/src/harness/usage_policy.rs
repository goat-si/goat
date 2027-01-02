//! Provider failures that no retry can fix: an unpaid account or an exhausted quota.

use goat2_contracts::{ProviderFailure, ProviderFailureClass};

/// Codes that name such a failure exactly, as the engine drivers report them. Limits that lift by
/// themselves are left out on purpose: HTTP 429, `rate_limit_error`, `account_rate_limit` and
/// `free_tier_limit` all reset, so a turn that waits for them recovers.
const TERMINAL_CODES: [&str; 8] = [
    "api_error_402",
    "billing_error",
    "billing_not_active",
    "billing_required",
    "credit_balance_exhausted",
    "insufficient_credits",
    "insufficient_quota",
    "payment_required",
];

/// Exact codes that represent transient overload or per-minute rate limits rather than exhausted
/// account quota windows.
const OVERLOAD_529_CODES: [&str; 4] = [
    "api_error_529",
    "overloaded_error",
    "service_overloaded",
    "capacity_overloaded",
];

const TRANSIENT_429_CODES: [&str; 5] = [
    "api_error_429",
    "rate_limit_error",
    "too_many_requests",
    "requests_per_minute",
    "tokens_per_minute",
];

const ACCOUNT_QUOTA_CODES: [&str; 4] = [
    "account_rate_limit",
    "free_tier_limit",
    "quota_exceeded",
    "usage_limit_exceeded",
];

/// Upper bound (2 minutes) for a short per-minute retry-after window treated as transient backoff.
pub const TRANSIENT_PER_MINUTE_MAX_MS: u64 = 120_000;

/// Distinction between terminal billing errors, transient per-minute 429/529 backoff, and true
/// account quota exhaustion eligible for thread snooze.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageLimitClassification {
    /// Non-retryable billing or credit exhaustion (0 retries, no snooze).
    TerminalBilling,
    /// Transient per-minute HTTP 429 or HTTP 529 overload: retry in-turn without quota snooze.
    TransientBackoff,
    /// Exhausted account/plan quota window: eligible for usage-limit snooze and auto-resume.
    AccountQuotaSnooze,
}

/// Classifies a provider rate-limit/overload failure so transient per-minute 429 and HTTP 529
/// stay strictly distinct from account quota snooze.
pub fn classify_rate_limit_failure(
    failure: &ProviderFailure,
    http_status: Option<u16>,
    retry_after_ms: Option<u64>,
) -> UsageLimitClassification {
    if TerminalUsagePolicy.is_terminal(failure) {
        return UsageLimitClassification::TerminalBilling;
    }
    let code = failure
        .code
        .as_deref()
        .map(|c| c.trim().to_ascii_lowercase());
    let msg = failure.message.to_ascii_lowercase();

    // HTTP 529 / overload is always transient server pressure, never an account quota snooze.
    if http_status == Some(529)
        || code
            .as_deref()
            .is_some_and(|c| OVERLOAD_529_CODES.contains(&c))
        || msg.contains("http 529")
        || msg.contains("status 529")
        || msg.contains("overloaded_error")
    {
        return UsageLimitClassification::TransientBackoff;
    }

    if code
        .as_deref()
        .is_some_and(|c| ACCOUNT_QUOTA_CODES.contains(&c))
    {
        return UsageLimitClassification::AccountQuotaSnooze;
    }

    let mentions_per_minute = msg.contains("per minute")
        || msg.contains("per-minute")
        || msg.contains("tokens per minute")
        || msg.contains("requests per minute")
        || msg.contains("rpm")
        || msg.contains("tpm");
    let mentions_account_quota = msg.contains("weekly limit")
        || msg.contains("daily limit")
        || msg.contains("5-hour")
        || msg.contains("usage limit")
        || msg.contains("plan limit")
        || msg.contains("account quota");

    let is_429 = http_status == Some(429)
        || code
            .as_deref()
            .is_some_and(|c| TRANSIENT_429_CODES.contains(&c))
        || msg.contains("http 429")
        || msg.contains("status 429");

    if is_429 && !mentions_account_quota {
        let short_window = retry_after_ms.is_some_and(|ms| ms <= TRANSIENT_PER_MINUTE_MAX_MS);
        let no_reset = failure
            .reset_at
            .as_ref()
            .and_then(|inner| inner.as_ref())
            .is_none();
        if mentions_per_minute || short_window || no_reset {
            return UsageLimitClassification::TransientBackoff;
        }
    }

    if failure.class == ProviderFailureClass::UsageLimit || mentions_account_quota {
        UsageLimitClassification::AccountQuotaSnooze
    } else {
        UsageLimitClassification::TransientBackoff
    }
}

/// Returns `true` only when a usage-limit event represents true account quota exhaustion eligible
/// for thread snooze (excluding transient per-minute 429 and HTTP 529 overload).
pub fn should_snooze_for_usage_limit(
    message: &str,
    code: Option<&str>,
    http_status: Option<u16>,
    retry_after_ms: Option<u64>,
    reset_at: Option<&str>,
) -> bool {
    let failure = ProviderFailure {
        class: ProviderFailureClass::UsageLimit,
        message: message.to_owned(),
        code: code.map(str::to_owned),
        retryable: Some(true),
        reset_at: reset_at.map(|r| Some(r.to_owned())),
        log: None,
    };
    classify_rate_limit_failure(&failure, http_status, retry_after_ms)
        == UsageLimitClassification::AccountQuotaSnooze
}

/// How often a run may wait for another attempt after a provider failure.
#[derive(Debug, Clone, Copy, Default)]
pub struct TerminalUsagePolicy;

impl TerminalUsagePolicy {
    /// `Some(0)` for a terminal quota or billing failure; None leaves the caller's own budget. Only the
    /// failure's code decides, never its text: a rate limit message often mentions payment.
    pub fn max_retries(self, failure: &ProviderFailure) -> Option<u32> {
        failure
            .code
            .as_deref()
            .is_some_and(Self::is_terminal_code)
            .then_some(0)
    }

    pub fn is_terminal(self, failure: &ProviderFailure) -> bool {
        self.max_retries(failure) == Some(0)
    }

    pub fn is_terminal_code(code: &str) -> bool {
        TERMINAL_CODES.contains(&code.trim().to_ascii_lowercase().as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::ProviderFailureClass;

    fn failure(class: ProviderFailureClass, code: Option<&str>, message: &str) -> ProviderFailure {
        ProviderFailure {
            class,
            message: message.into(),
            code: code.map(str::to_owned),
            retryable: Some(true),
            reset_at: None,
            log: None,
        }
    }

    #[test]
    fn exact_billing_and_quota_codes_get_no_retry() {
        for code in ["billing_error", "insufficient_quota", " Payment_Required "] {
            let failure = failure(ProviderFailureClass::ProviderError, Some(code), "x");
            assert_eq!(TerminalUsagePolicy.max_retries(&failure), Some(0), "{code}");
        }
    }

    #[test]
    fn limits_that_reset_and_text_about_payment_keep_the_budget() {
        for code in [
            Some("api_error_429"),
            Some("rate_limit_error"),
            Some("account_rate_limit"),
            Some("free_tier_limit"),
            None,
        ] {
            let failure = failure(
                ProviderFailureClass::UsageLimit,
                code,
                "Rate limit reached. Add a payment method to raise it.",
            );
            assert_eq!(TerminalUsagePolicy.max_retries(&failure), None, "{code:?}");
        }
    }

    #[test]
    fn transient_per_minute_429_and_http_529_stay_distinct_from_account_quota_snooze() {
        let overload = failure(
            ProviderFailureClass::UsageLimit,
            Some("api_error_529"),
            "HTTP 529 overloaded_error",
        );
        assert_eq!(
            classify_rate_limit_failure(&overload, Some(529), Some(5_000)),
            UsageLimitClassification::TransientBackoff
        );
        assert!(!should_snooze_for_usage_limit(
            "HTTP 529 service overloaded",
            Some("overloaded_error"),
            Some(529),
            None,
            Some("2027-01-01T01:00:00Z"),
        ));

        let per_minute_429 = failure(
            ProviderFailureClass::UsageLimit,
            Some("api_error_429"),
            "Rate limit reached: tokens per minute exceeded",
        );
        assert_eq!(
            classify_rate_limit_failure(&per_minute_429, Some(429), Some(30_000)),
            UsageLimitClassification::TransientBackoff
        );
        assert!(!should_snooze_for_usage_limit(
            "HTTP 429 rate limit exceeded (requests per minute)",
            Some("rate_limit_error"),
            Some(429),
            Some(45_000),
            None,
        ));

        let account_quota = ProviderFailure {
            reset_at: Some(Some("2027-01-01T06:00:00Z".into())),
            ..failure(
                ProviderFailureClass::UsageLimit,
                Some("account_rate_limit"),
                "Account 5-hour usage limit reached",
            )
        };
        assert_eq!(
            classify_rate_limit_failure(&account_quota, Some(429), None),
            UsageLimitClassification::AccountQuotaSnooze
        );
        assert!(should_snooze_for_usage_limit(
            "You have hit your 5-hour usage limit",
            None,
            None,
            None,
            Some("2027-01-01T06:00:00Z"),
        ));
    }
}
