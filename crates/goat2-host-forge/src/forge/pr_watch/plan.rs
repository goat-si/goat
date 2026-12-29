//! Plan reads from previous results, batched fingerprints and quota floors (v1
//! PullRequestWatchReactor.ts planRead).

use crate::forge::protocol::WatchFingerprintRead;

use super::model::{INTERVAL, Watch};

/// Without a fingerprint, a quiet pull request is read again after this long (v1 `QUIET_REREAD_MS`).
pub const QUIET_REREAD_MS: i64 = 10 * 60_000;

/// Activity is read again after this long although the fingerprint did not change: it misses edits
/// inside review threads (v1 `FINGERPRINT_REREAD_MS`).
pub const FINGERPRINT_REREAD_MS: i64 = 30 * 60_000;

/// The no-checks notice is due this long after a head with no checks (apply's 15 minutes).
pub const NO_CHECKS_MS: i64 = 15 * 60_000;

/// Pull requests read at once in one sweep (v1 `concurrency: 4`).
pub const GROUP_READS: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LastRead {
    /// When activity was last read completely (or the first read, if it never was).
    pub at_ms: i64,
    /// The linked summary when this was read, for pull requests without a fingerprint.
    pub snapshot: String,
    /// Checks still ran or mergeability was unknown (v1 `inFlight`).
    pub in_flight: bool,
    /// The forge reported no or placeholder check data: the fingerprint cannot tell when it fills in.
    pub checks_incomplete: bool,
    pub remarks_complete: bool,
    pub status: Option<String>,
    pub remarks: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReadPlan {
    pub detail: bool,
    pub activity: bool,
}

/// Nothing on the forge changes when the no-checks deadline passes, so it alone prompts a read.
pub fn checks_due(watch: &Watch, now: i64) -> bool {
    watch.checks_pending.is_none()
        || (!watch.no_checks_reported
            && watch
                .checks_waiting_since_ms
                .is_some_and(|since| now.saturating_sub(since) >= NO_CHECKS_MS))
}

/// v1 `planRead`.
pub fn plan(
    watch: &Watch,
    last: Option<&LastRead>,
    fingerprint: &WatchFingerprintRead,
    snapshot: &str,
    now: i64,
) -> ReadPlan {
    let full = ReadPlan {
        detail: true,
        activity: true,
    };
    let Some(last) = last else {
        return full;
    };
    let due = checks_due(watch, now);
    let fingerprint = match fingerprint {
        // A forge without fingerprints (not GitHub) keeps its reads on every sweep.
        WatchFingerprintRead::NotOffered => return full,
        WatchFingerprintRead::Missing => None,
        WatchFingerprintRead::Found(fingerprint) => Some(fingerprint),
    };
    let Some(fingerprint) = fingerprint else {
        let read = last.in_flight
            || !last.remarks_complete
            || last.snapshot != snapshot
            || now.saturating_sub(last.at_ms) >= QUIET_REREAD_MS;
        return ReadPlan {
            detail: read || due,
            activity: read,
        };
    };
    let activity = last.remarks.as_deref() != Some(fingerprint.remarks.as_str())
        || !last.remarks_complete
        || now.saturating_sub(last.at_ms) >= FINGERPRINT_REREAD_MS;
    ReadPlan {
        detail: activity
            || due
            || last.status.as_deref() != Some(fingerprint.status.as_str())
            || last.checks_incomplete,
        activity,
    }
}

/// A final update, one on its way to the thread, or one an older build wrote is only sent.
pub fn readable(watch: &Watch) -> bool {
    !watch
        .pending
        .as_ref()
        .is_some_and(|p| p.ended || p.batch.is_some() || p.base.is_none())
}

/// Watches of the same PR share a read. Fingerprints verify each target's credential before
/// batching or reuse.
pub fn group_key(watch: &Watch) -> (String, String, u32) {
    (
        watch.pr.host.to_ascii_lowercase(),
        watch.pr.repository.to_ascii_lowercase(),
        watch.pr.number.get(),
    )
}

pub fn retry_at_ms(retry_at: Option<u64>, now: i64) -> i64 {
    let floor = now + i64::try_from(INTERVAL.as_millis()).unwrap_or(i64::MAX);
    retry_at
        .and_then(|at| i64::try_from(at).ok())
        .unwrap_or(floor)
        .max(floor)
}
