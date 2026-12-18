//! When to renew and how long to wait after a failure.
//!
//! renew_at is domainRenewal.next (golang.org/x/crypto v0.58.0 acme/autocert/renewal.go:143-159) for the relay's
//! Manager, which leaves RenewBefore at zero: the threshold is the lesser of 30 days and a third of the certificate's
//! lifetime (30 days for Let's Encrypt's 90-day certificates, 2 days for 6-day ones), less a jitter of up to a
//! tenth of the threshold, capped at one hour. Go draws the jitter from math/rand; here the caller passes a
//! uniform draw in [0, 1) so tests can fix it.
//!
//! After a failed renewal while the certificate is still valid, Go waits 30 minutes plus up to 30 more
//! (renewal.go:76-80). Without a valid certificate Go retries on the next ClientHello at least createCertRetryAfter
//! (1 minute, autocert.go:41-45) after the failure; the background loop here starts there and doubles each
//! consecutive failure up to the renewal wait, so a CA outage or a broken DNS record does not use up Let's
//! Encrypt's failed-validation limit (5 per hour per account and host).

use std::time::{Duration, SystemTime};

use super::manager::RetryTimings;

/// The cap on the renewal threshold (renewal.go:147,149).
pub(crate) const MAX_RENEW_BEFORE: Duration = Duration::from_secs(30 * 24 * 3600);
/// The cap on the renewal jitter (renewal.go:151).
pub(crate) const MAX_JITTER: Duration = Duration::from_secs(3600);

/// When renewal of a certificate valid from not_before to not_after starts; unit is a draw in [0, 1).
pub(crate) fn renew_at(not_before: SystemTime, not_after: SystemTime, unit: f64) -> SystemTime {
    let lifetime = not_after.duration_since(not_before).unwrap_or_default();
    let threshold = (lifetime / 3).min(MAX_RENEW_BEFORE);
    let max_jitter = (threshold / 10).min(MAX_JITTER);
    let jitter = max_jitter.mul_f64(unit.clamp(0.0, 1.0));
    let before = threshold.saturating_sub(jitter);
    not_after.checked_sub(before).unwrap_or(not_before)
}

/// The wait after the failures-th consecutive failure without a valid certificate (failures >= 1).
pub(crate) fn missing_backoff(timings: &RetryTimings, failures: u32) -> Duration {
    let doublings = failures.saturating_sub(1).min(20);
    timings
        .first_retry
        .saturating_mul(1 << doublings)
        .min(timings.max_retry.max(timings.first_retry))
}

/// The wait after a failed renewal while the certificate is still valid: renew_retry plus up to as much again.
pub(crate) fn renew_backoff(timings: &RetryTimings, unit: f64) -> Duration {
    timings.renew_retry + timings.renew_retry.mul_f64(unit.clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve::acme::testdata::utc;

    const DAY: Duration = Duration::from_secs(24 * 3600);
    const HOUR: Duration = Duration::from_secs(3600);

    #[test]
    fn p3d_renewal_window_of_a_90_day_certificate_is_30_days() {
        let (nb, na) = (utc(2026, 9, 1), utc(2026, 11, 30));
        assert_eq!(renew_at(nb, na, 0.0), na - 30 * DAY);
        // Jitter moves the start later by at most an hour (a tenth of 30 days is 3 days, capped at 1 hour).
        assert_eq!(renew_at(nb, na, 0.5), na - 30 * DAY + HOUR / 2);
        assert!(renew_at(nb, na, 0.999_999) < na - 30 * DAY + HOUR);
    }

    #[test]
    fn p3d_renewal_window_of_short_certificates_is_a_third() {
        // Let's Encrypt's 6-day certificates: a third is 2 days; a tenth of that (4.8 hours) is capped at 1 hour.
        let nb = utc(2026, 10, 1);
        let na = nb + 6 * DAY;
        assert_eq!(renew_at(nb, na, 0.0), na - 2 * DAY);
        assert_eq!(renew_at(nb, na, 0.5), na - 2 * DAY + HOUR / 2);
        // A 3-hour certificate: threshold 1 hour, jitter up to 6 minutes.
        let na = nb + 3 * HOUR;
        assert_eq!(renew_at(nb, na, 0.0), na - HOUR);
        assert_eq!(renew_at(nb, na, 0.5), na - HOUR + Duration::from_secs(180));
        // Degenerate validities do not panic and never renew before notBefore.
        assert_eq!(renew_at(nb, nb, 0.5), nb);
        assert_eq!(renew_at(na, nb, 0.5), nb);
    }

    #[test]
    fn p3d_renewal_window_against_a_moving_clock() {
        // What the run loop does with the injected clock: before renew_at it waits, from renew_at on it renews.
        let (nb, na) = (utc(2026, 9, 1), utc(2026, 11, 30));
        let at = renew_at(nb, na, 0.0);
        for (now, due) in [
            (utc(2026, 10, 1), false),
            (utc(2026, 10, 31), true),
            (utc(2026, 11, 5), true),
        ] {
            assert_eq!(
                now >= at,
                due,
                "{:?}",
                chrono::DateTime::<chrono::Utc>::from(now)
            );
        }
        assert_eq!(at.duration_since(utc(2026, 10, 1)).unwrap(), 30 * DAY);
    }

    #[test]
    fn p3d_retry_backoff() {
        let t = RetryTimings::default();
        let waits: Vec<Duration> = (1..=8).map(|n| missing_backoff(&t, n)).collect();
        let minutes: Vec<u64> = waits.iter().map(|d| d.as_secs() / 60).collect();
        assert_eq!(minutes, [1, 2, 4, 8, 16, 30, 30, 30]);
        assert_eq!(missing_backoff(&t, u32::MAX), t.max_retry);
        assert_eq!(renew_backoff(&t, 0.0), 30 * Duration::from_secs(60));
        assert_eq!(renew_backoff(&t, 0.5), 45 * Duration::from_secs(60));
    }
}
