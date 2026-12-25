//! Provider failures that no retry can fix: an unpaid account or an exhausted quota.

use goat2_contracts::ProviderFailure;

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
}
