//! Cursor Origin response classification.

use super::super::v1_bridge::{Failure, FailureReason};

/// `OriginCli.ts:141` classifies a non-success response. The provider's error text is
/// deliberately discarded: it may contain secrets and the bridge only uses reason/retryAt.
pub(super) fn classify(
    status: u16,
    retry_after: Option<&str>,
    reset: Option<&str>,
    now: u64,
) -> Failure {
    let reason = match status {
        401 => FailureReason::Unauthenticated,
        429 => FailureReason::RateLimited,
        404 => FailureReason::NotFound,
        _ => FailureReason::Failed,
    };
    let retry_at = if reason == FailureReason::RateLimited {
        retry_after
            .and_then(|value| crate::forge::native::http::retry_after_value(value, now))
            .or_else(|| {
                reset
                    .and_then(|value| value.trim().parse::<f64>().ok())
                    .map(|value| value * 1000.0)
                    .filter(|value| {
                        value.is_finite() && *value > now as f64 && *value <= u64::MAX as f64
                    })
                    .map(|value| (value as u64).min(now.saturating_add(300_000)))
            })
    } else {
        None
    };
    Failure { reason, retry_at }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_retry_after_date_and_reset_are_bounded() {
        let now = 1_000;
        for (after, reset, expected) in [
            (Some("Thu, 01 Jan 1970 00:00:00 GMT"), None, now),
            (Some("99999"), None, now + 300_000),
            (Some("Thu, 01 Jan 2099 00:00:00 GMT"), None, now + 300_000),
            (None, Some("99999"), now + 300_000),
        ] {
            assert_eq!(classify(429, after, reset, now).retry_at, Some(expected));
        }
    }

    #[test]
    fn origin_response_status_and_retry() {
        assert_eq!(
            classify(401, None, None, 1_000).reason,
            FailureReason::Unauthenticated
        );
        assert_eq!(
            classify(404, None, None, 1_000).reason,
            FailureReason::NotFound
        );
        assert_eq!(
            classify(403, Some("5"), None, 1_000).reason,
            FailureReason::Failed
        );
        assert_eq!(
            classify(429, Some("120"), Some("999"), 1_000).retry_at,
            Some(121_000)
        );
        assert_eq!(
            classify(429, Some("Thu, 01 Jan 1970 00:02:01 GMT"), None, 1_000).retry_at,
            Some(121_000)
        );
        assert_eq!(
            classify(429, Some("later"), Some("120"), 1_000).retry_at,
            Some(120_000)
        );
        assert_eq!(classify(429, None, Some("1"), 1_000).retry_at, None);
    }
}
