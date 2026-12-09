//! The watch cursor: what a watch has seen of a pull request (head, checks, remarks), and the
//! workflow approval bookkeeping. Moved out of goat2-host-core's core/pr_watch.rs (Wave F).

use crate::forge::protocol::{PullRequestActivity, PullRequestRemark};
use goat2_contracts::{
    PullRequestCheck, PullRequestCheckStatus, PullRequestDetail, PullRequestMergeability,
};

use super::model::{Cursor, Watch};

pub fn timestamp(remark: &PullRequestRemark) -> &str {
    remark.edited_at.as_deref().unwrap_or(&remark.created_at)
}
pub fn time(value: &str) -> Result<chrono::DateTime<chrono::FixedOffset>, String> {
    chrono::DateTime::parse_from_rfc3339(value)
        .map_err(|_| "forge returned an invalid remark timestamp".to_owned())
}
pub fn gate(checks: Option<&Vec<PullRequestCheck>>) -> Option<Vec<String>> {
    let checks = checks?;
    if checks.is_empty() || checks.iter().any(|c| c.placeholder == Some(true)) {
        return None;
    }
    let required = checks.iter().any(|c| c.required == Some(true));
    let gate: Vec<_> = checks
        .iter()
        .filter(|c| !required || c.required == Some(true))
        .collect();
    if gate.iter().any(|c| {
        matches!(
            c.status,
            PullRequestCheckStatus::Pending
                | PullRequestCheckStatus::ActionRequired
                | PullRequestCheckStatus::Unknown(_)
        )
    }) {
        return None;
    }
    let mut values: Vec<String> = gate
        .iter()
        .map(|c| {
            format!(
                "{}\u{0}{}\u{0}{}",
                c.name,
                c.url.as_deref().unwrap_or(""),
                serde_json::to_value(&c.status)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_default()
            )
        })
        .collect();
    values.sort();
    Some(values)
}
pub fn complete(activity: &PullRequestActivity) -> Result<(), String> {
    if activity.comments_truncated || activity.review_threads_truncated {
        return Err("forge activity is incomplete; no watch cursor was advanced".to_owned());
    }
    for remark in &activity.comments {
        time(timestamp(remark))?;
    }
    Ok(())
}
pub fn cursor(
    detail: &PullRequestDetail,
    activity: Option<&PullRequestActivity>,
    old: Option<&Cursor>,
) -> Result<Cursor, String> {
    let mut through = old
        .map(|c| c.remarks_through.clone())
        .unwrap_or_else(goat2_host_kit::util::now_rfc3339);
    let mut ids = old.map(|c| c.remark_ids.clone()).unwrap_or_default();
    if let Some(activity) = activity {
        complete(activity)?;
        for remark in &activity.comments {
            let at = timestamp(remark);
            let ordering = time(at)?.cmp(&time(&through)?);
            if ordering.is_gt() {
                through = at.to_owned();
                ids.clear();
            }
            if ordering.is_ge() {
                ids.insert(remark.id.clone());
            }
        }
    } else if old.is_none() {
        return Err("a complete activity baseline is required".to_owned());
    }
    let checks_incomplete = detail
        .checks
        .as_ref()
        .is_none_or(|checks| checks.iter().any(|c| c.placeholder == Some(true)));
    let checks = match detail.checks.as_ref() {
        None => old
            .map(|c| c.checks.clone())
            .ok_or("forge did not report check data")?,
        Some(checks) if checks.iter().any(|c| c.placeholder == Some(true)) => old
            .map(|c| c.checks.clone())
            .ok_or("forge check data is incomplete")?,
        Some(checks) => gate(Some(checks)),
    };
    Ok(Cursor {
        merge_queue_removal: detail
            .merge_queue_removal
            .as_ref()
            .map(|event| event.id.clone())
            .or_else(|| old.and_then(|cursor| cursor.merge_queue_removal.clone())),
        merge_queue_baselined: true,
        rebase_required: detail
            .summary
            .rebase_required
            .or_else(|| old.and_then(|c| c.rebase_required)),
        rebase_notified: old.is_some_and(|c| {
            let moved = !checks_incomplete && c.head.is_some() && detail.head_sha != c.head;
            let transition = detail.summary.rebase_required == Some(true)
                && (c.rebase_required == Some(false) || (moved && c.rebase_required.is_some()));
            transition || (!moved && c.rebase_notified)
        }),
        head: if checks_incomplete {
            old.and_then(|c| c.head.clone())
        } else {
            detail.head_sha.clone()
        },
        checks,
        remarks_through: through,
        remark_ids: ids,
        state: detail.summary.state.clone(),
        mergeability: detail.summary.mergeability.clone(),
        failed_checks: if checks_incomplete {
            old.and_then(|c| c.failed_checks.clone())
        } else {
            let mut names: Vec<_> = detail
                .checks
                .as_ref()
                .into_iter()
                .flatten()
                .filter(|c| {
                    matches!(
                        c.status,
                        PullRequestCheckStatus::Failure | PullRequestCheckStatus::Cancelled
                    )
                })
                .map(|c| c.name.clone())
                .collect();
            names.sort();
            names.dedup();
            Some(names)
        },
        approval_head: old.and_then(|c| c.approval_head.clone()),
        approval_checks: old.and_then(|c| c.approval_checks.clone()),
        workflow_approvals_required: old.and_then(|c| {
            if !checks_incomplete && c.head.is_some() && detail.head_sha != c.head {
                None
            } else {
                c.workflow_approvals_required
            }
        }),
        context: old.map_or_else(Vec::new, |c| c.context.clone()),
        conflicting: match detail.summary.mergeability {
            Some(PullRequestMergeability::Conflicting) => true,
            Some(PullRequestMergeability::Mergeable) => false,
            _ => old.is_some_and(|c| c.conflicting),
        },
    })
}

// Remember the checks against which the approval read succeeded. An incomplete checks read
// cannot establish that checks changed; a missing approval value always retries.
pub fn approval_check_states(detail: &PullRequestDetail) -> Option<Vec<String>> {
    let checks = detail.checks.as_ref()?;
    if checks.iter().any(|check| check.placeholder == Some(true)) {
        return None;
    }
    let mut states: Vec<_> = checks
        .iter()
        .map(|check| {
            serde_json::to_string(&(&check.name, &check.status, &check.required, &check.url))
                .expect("check fields are serializable")
        })
        .collect();
    states.sort();
    Some(states)
}

/// Whether the watch needs a fresh workflow approvals read for this detail: none succeeded yet, or
/// the head or the checks changed since the last one.
pub fn approval_read_due(watch: &Watch, detail: &PullRequestDetail) -> bool {
    // A pending update may have read approvals after the last delivered cursor.
    let cursor = watch
        .pending
        .as_ref()
        .map_or(&watch.cursor, |pending| &pending.cursor);
    let states = approval_check_states(detail);
    let checks_changed = states
        .as_ref()
        .is_some_and(|states| Some(states) != cursor.approval_checks.as_ref());
    let head_changed = detail.head_sha.is_some() && detail.head_sha != cursor.approval_head;
    cursor.workflow_approvals_required.is_none() || head_changed || checks_changed
}

pub fn approval_change(before: Option<u32>, after: Option<u32>) -> Option<String> {
    after
        .filter(|count| *count > 0 && Some(*count) != before)
        .map(|count| {
            format!(
                "- {count} workflow {} awaiting approval.",
                if count == 1 { "run is" } else { "runs are" }
            )
        })
}
