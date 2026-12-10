//! `pr.detail` (helper `getPullRequestDetail`).
use super::transport::{Admission, Ctx, fixed_failure};
use super::{api, core, detail_extras, mapping, people};
use crate::forge::ForgeError;
use serde_json::{Value, json};
use std::time::Duration;

/// `OPTIONAL_ASSIGNEE_DEADLINE_MS`: the optional assignee and milestone reads give up after 5 s.
const OPTIONAL_DEADLINE: Duration = Duration::from_secs(5);

pub(crate) async fn rpc_detail(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let key = mapping::key(params)?;
    // The helper starts the milestone read, the assignee read and the core read together
    // (withOptionalAssigneeRead around the baseline): all three pass admission before any is sent,
    // so a rate limit on one never holds the others, and they go out in the helper's recorded order.
    let mut tickets = cx
        .admit_together(&[
            Admission::rest("readMilestone"),
            Admission {
                allow_reserve: true,
                ..Admission::graphql("assigneeCandidates")
            },
            Admission::graphql("getPullRequestDetail"),
        ])
        .into_iter();
    let (Some(milestone_ticket), Some(assignee_ticket), Some(core_ticket)) =
        (tickets.next(), tickets.next(), tickets.next())
    else {
        return Err(ForgeError::Transport);
    };
    let milestone = optional(
        tokio::time::timeout(
            OPTIONAL_DEADLINE,
            people::read_milestone(&cx.with_ticket(milestone_ticket), params),
        )
        .await,
    )?;
    let assignees = optional(
        tokio::time::timeout(
            OPTIONAL_DEADLINE,
            people::read_assignees(&cx.with_ticket(assignee_ticket), params),
        )
        .await,
    )?;
    let started = cx.now();
    let result = core::change_request(
        &cx.with_ticket(core_ticket),
        key.host,
        key.repository,
        key.number,
    )
    .await
    .map_err(|e| fixed_failure(&e))?;
    api::verify_pr_url(key.host, key.repository, key.number, &result.url)?;
    let serialized = serde_json::to_value(&result).map_err(|_| ForgeError::Transport)?;
    let mut detail = mapping::to_detail(&key, &serialized, &cx.now_iso())?;
    detail["maintainerCanModify"] = json!(result.maintainer_can_modify);
    if let Some(value) = result.viewer_permissions.get("maintainerEdits") {
        detail["canEditMaintainerEdits"] = value.clone();
    }
    let budget = detail_extras::closing_issues_budget_ms(cx.now().saturating_sub(started));
    if budget > 0 {
        let read = detail_extras::merge_queue_state(cx, key.host, key.repository, key.number);
        match tokio::time::timeout(Duration::from_millis(budget), read).await {
            Ok(Ok(state)) if result.head_sha.as_deref() == Some(state.head_sha.as_str()) => {
                detail["mergeQueue"] = json!({"enabled":state.queue_enabled,"autoMergeAllowed":state.auto_merge_allowed,"entryState":state.entry_state});
            }
            Ok(Err(super::transport::GhError::Fence(ForgeError::Cancelled))) => {
                return Err(ForgeError::Cancelled);
            }
            _ => {}
        }
    }
    let budget = detail_extras::closing_issues_budget_ms(cx.now().saturating_sub(started));
    detail["requiredPolicy"] = if budget > 0 {
        tokio::time::timeout(
            Duration::from_millis(budget),
            detail_extras::required_policy(
                cx,
                key.repository,
                key.number,
                result.head_sha.as_deref(),
                &result.base_branch,
            ),
        )
        .await
        .unwrap_or_else(|_| json!({"state":"unknown","contexts":[],"checkApps":[]}))
    } else {
        json!({"state":"unknown","contexts":[],"checkApps":[]})
    };
    let budget = detail_extras::closing_issues_budget_ms(cx.now().saturating_sub(started));
    if budget > 0
        && let Ok(Some(value)) = tokio::time::timeout(
            Duration::from_millis(budget),
            detail_extras::closing_issues(cx, key.host, key.repository, key.number),
        )
        .await
    {
        detail["closingIssues"] = value;
    }
    if let Some(value) = assignees {
        detail["assignees"] = value;
    }
    if let Some(value) = milestone {
        detail["milestone"] = value;
    }
    Ok(detail)
}

fn optional(
    result: Result<Result<Value, ForgeError>, tokio::time::error::Elapsed>,
) -> Result<Option<Value>, ForgeError> {
    match result {
        Ok(Ok(value)) => Ok(Some(value)),
        Ok(Err(error @ (ForgeError::Cancelled | ForgeError::BadRequest))) => Err(error),
        _ => Ok(None),
    }
}

#[cfg(test)]
#[path = "detail_tests.rs"]
mod tests;
