//! Deterministic CI check rollup computation for pull requests.

use goat2_contracts::{PullRequestCheck, PullRequestCheckStatus, PullRequestChecksState};

use super::{PrCheckConclusion, PrCheckRollup, PrCheckRollupState, PrCheckRun, PrCheckStatus};

/// Compute an aggregate CI check rollup from individual check runs.
///
/// Precedence order:
/// 1. `Empty` when no checks exist.
/// 2. `Failing` if any check failed, timed out, or requires action.
/// 3. `Pending` if any check is queued, in progress, or concluded pending.
/// 4. `Cancelled` if any check was cancelled (and none failed/pending).
/// 5. `Passing` when all remaining checks succeeded, were skipped, or were neutral.
pub fn compute_check_rollup(checks: &[PrCheckRun]) -> PrCheckRollup {
    let mut rollup = PrCheckRollup {
        state: PrCheckRollupState::Empty,
        total: checks.len() as u32,
        passed: 0,
        failed: 0,
        pending: 0,
        skipped: 0,
        neutral: 0,
        cancelled: 0,
    };

    if checks.is_empty() {
        return rollup;
    }

    for check in checks {
        if check.status != PrCheckStatus::Completed {
            rollup.pending = rollup.pending.saturating_add(1);
            continue;
        }
        match check.conclusion {
            PrCheckConclusion::Success => rollup.passed = rollup.passed.saturating_add(1),
            PrCheckConclusion::Failure
            | PrCheckConclusion::TimedOut
            | PrCheckConclusion::ActionRequired => {
                rollup.failed = rollup.failed.saturating_add(1);
            }
            PrCheckConclusion::Pending => rollup.pending = rollup.pending.saturating_add(1),
            PrCheckConclusion::Skipped => rollup.skipped = rollup.skipped.saturating_add(1),
            PrCheckConclusion::Neutral => rollup.neutral = rollup.neutral.saturating_add(1),
            PrCheckConclusion::Cancelled => rollup.cancelled = rollup.cancelled.saturating_add(1),
        }
    }

    rollup.state = if rollup.failed > 0 {
        PrCheckRollupState::Failing
    } else if rollup.pending > 0 {
        PrCheckRollupState::Pending
    } else if rollup.cancelled > 0 {
        PrCheckRollupState::Cancelled
    } else {
        PrCheckRollupState::Passing
    };

    rollup
}

/// The checks of a `PullRequestDetail`, counted by status, with the one state a chip shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullRequestChecksRollup {
    /// Absent when nothing passed, failed or waits: no checks, or only skipped, neutral or unknown.
    pub state: Option<PullRequestChecksState>,
    pub total: u32,
    pub passed: u32,
    pub failed: u32,
    pub cancelled: u32,
    pub action_required: u32,
    pub pending: u32,
    pub skipped: u32,
    pub neutral: u32,
    /// Checks with a status this build does not know.
    pub unknown: u32,
}

/// Roll up the checks the host sends, by the rule the host's forge providers use for `checksState`
/// (v1 `rollupCheckStatuses`): failed or cancelled, then pending or awaiting action, then passed. A
/// status from a newer host is never reported as passing.
pub fn rollup_pull_request_checks(checks: &[PullRequestCheck]) -> PullRequestChecksRollup {
    let mut rollup = PullRequestChecksRollup::default();
    for check in checks {
        rollup.total += 1;
        *match check.status {
            PullRequestCheckStatus::Success => &mut rollup.passed,
            PullRequestCheckStatus::Failure => &mut rollup.failed,
            PullRequestCheckStatus::Cancelled => &mut rollup.cancelled,
            PullRequestCheckStatus::ActionRequired => &mut rollup.action_required,
            PullRequestCheckStatus::Pending => &mut rollup.pending,
            PullRequestCheckStatus::Skipped => &mut rollup.skipped,
            PullRequestCheckStatus::Neutral => &mut rollup.neutral,
            PullRequestCheckStatus::Unknown(_) => &mut rollup.unknown,
        } += 1;
    }
    rollup.state = if rollup.failed + rollup.cancelled > 0 {
        Some(PullRequestChecksState::Failing)
    } else if rollup.pending + rollup.action_required > 0 {
        Some(PullRequestChecksState::Pending)
    } else if rollup.passed > 0 && rollup.unknown == 0 {
        Some(PullRequestChecksState::Passing)
    } else {
        None
    };
    rollup
}
