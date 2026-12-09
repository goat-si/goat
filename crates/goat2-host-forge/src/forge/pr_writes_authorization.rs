//! Capability and viewer-permission checks for PR writes, and default merge method selection.

use super::*;

pub(super) fn select_default_method(
    method: &str,
    input: &mut Value,
    caps: &PullRequestCapabilities,
    viewer: &PullRequestViewerPermissions,
    merge: Option<&MergeCapabilities>,
) -> Result<(), ForgeHostError> {
    if method != "pr.run_action" {
        return Ok(());
    }
    let action = input
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    if matches!(action.as_str(), "merge" | "enable-auto-merge")
        && input.get("mergeMethod").is_none()
    {
        let selected = ["merge", "squash", "rebase", "fast-forward"]
            .into_iter()
            .find(|strategy| {
                caps.merge_methods.iter().any(|value| value == strategy)
                    && (input.get("headSha").is_none()
                        || caps
                            .expected_head_merge_methods
                            .as_ref()
                            .is_some_and(|v| v.iter().any(|value| value == strategy)))
                    && merge.is_some_and(|m| match *strategy {
                        "merge" => m.merge,
                        "squash" => m.squash,
                        "rebase" => m.rebase,
                        _ => m.fast_forward == Some(true),
                    })
            })
            .ok_or_else(|| ForgeHostError::Precondition("No merge method is available.".into()))?;
        input["mergeMethod"] = Value::String(selected.into());
    }
    if action == "update-branch" && input.get("updateMethod").is_none() {
        let selected = ["merge", "rebase"]
            .into_iter()
            .find(|strategy| {
                caps.update_methods
                    .as_ref()
                    .is_some_and(|v| v.iter().any(|x| x == strategy))
                    && viewer
                        .update_methods
                        .as_ref()
                        .is_some_and(|v| v.iter().any(|x| x == strategy))
            })
            .ok_or_else(|| {
                ForgeHostError::Precondition("No branch update method is available.".into())
            })?;
        input["updateMethod"] = Value::String(selected.into());
    }
    Ok(())
}

pub(super) fn authorize(
    method: &str,
    input: &Value,
    caps: &PullRequestCapabilities,
    viewer: &PullRequestViewerPermissions,
    merge: Option<&MergeCapabilities>,
) -> Result<(), ForgeHostError> {
    let deny = || ForgeHostError::Precondition(OPERATION_NOT_PERMITTED.into());
    let invalid = || ForgeHostError::InvalidRequest("Invalid pull request write input.".into());
    let input = input.as_object().ok_or_else(invalid)?;
    let includes = |items: &[String], value: &str| items.iter().any(|item| item == value);
    let allowed = match method {
        "pr.run_action" => {
            let action = input
                .get("action")
                .and_then(Value::as_str)
                .ok_or_else(invalid)?;
            // v1 PullRequestService.ts:1667-1681 refuses a head guard on other actions or stacks.
            // A re-run of failed checks is bound to the head the viewer saw (#4156); the helper
            // refuses it without one (apps/forge-helper/src/pr-writes.ts).
            if input.contains_key("headSha")
                && (!matches!(
                    action,
                    "merge"
                        | "enable-auto-merge"
                        | "rerun-failed-checks"
                        | "cancel-workflow-run"
                        | "rerun-all-checks"
                        | "enqueue-merge-queue"
                        | "dequeue-merge-queue"
                        | "dispatch-workflow"
                        | "approve-deployment"
                        | "reject-deployment"
                ) || input.contains_key("stackNumber"))
            {
                return Err(deny());
            }
            if action == "rerun-failed-checks" && !input.contains_key("headSha") {
                return Err(invalid());
            }
            if matches!(
                action,
                "rerun-all-checks" | "enqueue-merge-queue" | "dequeue-merge-queue"
            ) && (!input.contains_key("headSha")
                || input
                    .keys()
                    .any(|key| !["action", "headSha"].contains(&key.as_str())))
            {
                return Err(invalid());
            }
            if matches!(action, "approve-deployment" | "reject-deployment") {
                if !input.contains_key("headSha")
                    || input
                        .get("runId")
                        .and_then(Value::as_u64)
                        .is_none_or(|id| id == 0 || id > 9_007_199_254_740_991)
                    || input
                        .get("environmentIds")
                        .and_then(Value::as_array)
                        .is_none_or(|ids| ids.is_empty() || ids.len() > 30)
                    || input.keys().any(|key| {
                        !["action", "headSha", "runId", "environmentIds", "message"]
                            .contains(&key.as_str())
                    })
                {
                    return Err(invalid());
                }
            } else if action == "cancel-workflow-run" {
                if !input.contains_key("headSha")
                    || input
                        .get("runId")
                        .and_then(Value::as_u64)
                        .is_none_or(|id| id == 0 || id > 9_007_199_254_740_991)
                    || input
                        .keys()
                        .any(|key| !["action", "headSha", "runId"].contains(&key.as_str()))
                {
                    return Err(invalid());
                }
            } else if input.contains_key("runId") {
                return Err(invalid());
            }
            if action == "dispatch-workflow" {
                if !input.contains_key("headSha")
                    || !input.contains_key("workflowId")
                    || !input.contains_key("workflowInputs")
                    || input.keys().any(|key| {
                        !["action", "headSha", "workflowId", "workflowInputs"]
                            .contains(&key.as_str())
                    })
                {
                    return Err(invalid());
                }
            } else if input.contains_key("workflowId") || input.contains_key("workflowInputs") {
                return Err(invalid());
            }
            if !includes(&caps.actions, action) || !includes(&viewer.actions, action) {
                return Err(deny());
            }
            if action == "dismiss-review" && !viewer.request_reviewers {
                return Err(deny());
            }
            if action == "delete-branch" && caps.delete_branch != Some(true) {
                return Err(deny());
            }
            if action == "merge" || action == "enable-auto-merge" {
                let strategy = input
                    .get("mergeMethod")
                    .and_then(Value::as_str)
                    .unwrap_or("merge");
                let available = merge.is_some_and(|m| match strategy {
                    "merge" => m.merge,
                    "squash" => m.squash,
                    "rebase" => m.rebase,
                    "fast-forward" => m.fast_forward == Some(true),
                    _ => false,
                });
                if !available || !includes(&caps.merge_methods, strategy) {
                    return Err(deny());
                }
                if input.get("headSha").is_some()
                    && !caps
                        .expected_head_merge_methods
                        .as_deref()
                        .is_some_and(|v| includes(v, strategy))
                {
                    return Err(deny());
                }
            }
            if action == "update-branch" {
                let strategy = input
                    .get("updateMethod")
                    .and_then(Value::as_str)
                    .unwrap_or("merge");
                if !caps
                    .update_methods
                    .as_deref()
                    .is_some_and(|v| includes(v, strategy))
                    || !viewer
                        .update_methods
                        .as_deref()
                        .is_some_and(|v| includes(v, strategy))
                {
                    return Err(deny());
                }
            }
            if input.contains_key("stackNumber") || input.contains_key("expectedStackHeads") {
                return Err(deny());
            }
            true
        }
        "pr.comment" => caps.comment && viewer.comment,
        "pr.update" => {
            caps.edit.as_ref().is_some_and(|e| e.change_request)
                && viewer.edit_change_request == Some(true)
                && (!input.contains_key("baseRefName")
                    || includes(&viewer.actions, "approve-workflows"))
                && (!input.contains_key("maintainerCanModify")
                    || (caps.edit.as_ref().and_then(|e| e.maintainer_edits) == Some(true)
                        && viewer.maintainer_edits == Some(true)))
        }
        "pr.update_comment" => {
            let deleting = matches!(
                input.get("kind").and_then(Value::as_str),
                Some("delete-issue-comment" | "delete-review-comment")
            );
            viewer.comment
                && if deleting {
                    caps.delete_comment == Some(true)
                } else {
                    caps.edit.as_ref().is_some_and(|e| e.comment)
                }
        }
        "pr.submit_review" => {
            let verdict = input
                .get("verdict")
                .and_then(Value::as_str)
                .ok_or_else(invalid)?;
            let comments = input
                .get("comments")
                .and_then(Value::as_array)
                .ok_or_else(invalid)?;
            if comments
                .iter()
                .any(|comment| comment.get("startPosition").is_some())
                && caps.review.range_comment != Some(true)
            {
                return Err(deny());
            }
            includes(&caps.review.verdicts, verdict)
                && includes(&viewer.verdicts, verdict)
                && (comments.is_empty() || (caps.review.inline_comment && viewer.comment))
        }
        "pr.reply_thread" => caps.review.reply && viewer.comment,
        "pr.set_thread_resolution" => caps.review.resolve && viewer.resolve,
        "pr.set_reaction" => caps.reactions == Some(true) && viewer.comment,
        "pr.set_file_viewed" => caps.viewed_files.as_deref() == Some("host"),
        "pr.reviewer_candidates" => caps.reviewers.list_candidates && viewer.request_reviewers,
        "pr.request_reviewers" => caps.reviewers.request && viewer.request_reviewers,
        "pr.base_candidates" => {
            caps.edit.as_ref().is_some_and(|e| e.change_request)
                && viewer.edit_change_request == Some(true)
                && includes(&viewer.actions, "approve-workflows")
        }
        "pr.label_candidates" | "pr.set_labels" => {
            caps.labels == Some(true) && viewer.labels == Some(true)
        }
        "pr.assignee_candidates" | "pr.set_assignees" => {
            caps.assignees == Some(true) && viewer.assignees == Some(true)
        }
        "pr.milestone_candidates" | "pr.set_milestone" => {
            caps.milestone == Some(true) && viewer.milestone == Some(true)
        }
        _ => return Err(invalid()),
    };
    if allowed { Ok(()) } else { Err(deny()) }
}
