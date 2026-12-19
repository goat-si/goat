//! Deterministic CI check rollup computation for pull requests.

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
