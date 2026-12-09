//! Shape checks for PR and issue write inputs and for the provider's write responses.

use super::*;

pub(super) fn issue_input_valid(method: &str, input: &Value) -> bool {
    let Some(map) = input.as_object() else {
        return false;
    };
    let text = |name: &str, limit: usize, required: bool| match map.get(name) {
        None => !required,
        Some(Value::String(value)) => {
            value.encode_utf16().count() <= limit && (!required || !value.trim().is_empty())
        }
        _ => false,
    };
    let names = |name: &str, limit: usize| match map.get(name) {
        None => true,
        Some(Value::Array(items)) if items.len() <= 30 => {
            let mut seen = std::collections::HashSet::new();
            items.iter().all(|item| {
                item.as_str().is_some_and(|value| {
                    !value.is_empty()
                        && value.trim() == value
                        && value.encode_utf16().count() <= limit
                        && !value.chars().any(char::is_control)
                        && seen.insert(value.to_lowercase())
                })
            })
        }
        _ => false,
    };
    let keys = |allowed: &[&str]| map.keys().all(|key| allowed.contains(&key.as_str()));
    match method {
        "issue.capabilities" => map.is_empty(),
        "issue.candidates" => {
            keys(&["query"])
                && text("query", 100, false)
                && map.get("query").is_none_or(|value| {
                    value
                        .as_str()
                        .is_some_and(|q| !q.is_empty() && q.trim() == q)
                })
        }
        "issue.create" => {
            keys(&["title", "body", "labels", "assignees"])
                && text("title", 1024, true)
                && map.contains_key("body")
                && text("body", 65536, false)
                && names("labels", 256)
                && names("assignees", 100)
        }
        "issue.comment" => keys(&["body"]) && text("body", 65536, true),
        "issue.update" => {
            keys(&["title", "body", "labels", "assignees"])
                && !map.is_empty()
                && text("title", 1024, false)
                && map
                    .get("title")
                    .is_none_or(|v| v.as_str().is_some_and(|s| !s.trim().is_empty()))
                && text("body", 65536, false)
                && names("labels", 256)
                && names("assignees", 100)
        }
        "issue.state" => {
            keys(&["state", "stateReason"])
                && match (
                    map.get("state").and_then(Value::as_str),
                    map.get("stateReason"),
                ) {
                    (Some("open"), None | Some(Value::String(_))) => map
                        .get("stateReason")
                        .is_none_or(|v| v.as_str() == Some("reopened")),
                    (Some("closed"), None) => true,
                    (Some("closed"), Some(Value::String(reason))) => {
                        matches!(reason.as_str(), "completed" | "not_planned")
                    }
                    _ => false,
                }
        }
        _ => false,
    }
}

/// Split the same host and credential scope into bounded batches.

pub(super) fn valid_response(method: &str, value: &Value, request: &PullRequestRef) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    match method {
        "pr.run_action" => {
            object.keys().all(|key| key == "summary")
                && object.get("summary").is_none_or(|summary| {
                    serde_json::from_value::<goat2_contracts::PullRequestSummary>(summary.clone())
                        .is_ok_and(|s| {
                            s.host == request.host
                                && s.repository == request.repository
                                && s.number == request.number
                        })
                })
        }
        "pr.reviewer_candidates" => serde_json::from_value::<
            goat2_contracts::PullRequestReviewerCandidateList,
        >(value.clone())
        .is_ok(),
        "pr.base_candidates" => {
            object.len() == 2
                && value.get("truncated").is_some_and(Value::is_boolean)
                && value
                    .get("candidates")
                    .and_then(Value::as_array)
                    .is_some_and(|items| {
                        items.len() <= 100
                            && items.iter().all(|v| {
                                v.as_str().is_some_and(|s| {
                                    !s.is_empty()
                                        && s.trim() == s
                                        && s.len() <= 255
                                        && !s.chars().any(|c| c.is_control() || c == ' ')
                                })
                            })
                    })
        }
        "pr.label_candidates" => {
            serde_json::from_value::<goat2_contracts::PullRequestLabelCandidateList>(value.clone())
                .is_ok()
        }
        "pr.assignee_candidates" => serde_json::from_value::<
            goat2_contracts::PullRequestAssigneeCandidateList,
        >(value.clone())
        .is_ok(),
        "pr.milestone_candidates" => serde_json::from_value::<
            goat2_contracts::PullRequestMilestoneCandidateList,
        >(value.clone())
        .is_ok(),
        _ => object.is_empty(),
    }
}

pub(super) fn validate_input(method: &str, input: &Value) -> Result<(), ForgeHostError> {
    let fields: &[&str] = match method {
        "pr.run_action" => &[
            "action",
            "headSha",
            "mergeMethod",
            "updateMethod",
            "stackNumber",
            "expectedStackHeads",
            "replyWithSummary",
            "runId",
            "reviewId",
            "message",
            "workflowId",
            "workflowInputs",
            "environmentIds",
        ],
        "pr.update" => &["title", "body", "maintainerCanModify", "baseRefName"],
        "pr.comment" => &["body"],
        "pr.update_comment" => &["commentId", "kind", "body"],
        "pr.submit_review" => &["expectedHeadSha", "verdict", "body", "comments", "revision"],
        "pr.reply_thread" => &["threadId", "body"],
        "pr.set_thread_resolution" => &["threadId", "resolved"],
        "pr.set_reaction" => &["subjectId", "content", "reacted"],
        "pr.set_file_viewed" => &["path", "viewed"],
        "pr.reviewer_candidates" => &["query"],
        "pr.request_reviewers" => &["reviewers", "requested"],
        "pr.label_candidates" => &[],
        "pr.base_candidates" => &[],
        "pr.set_labels" => &["labels", "applied"],
        "pr.assignee_candidates" => &["query"],
        "pr.set_assignees" => &["assignees", "assigned"],
        "pr.milestone_candidates" => &["query"],
        "pr.set_milestone" => &["milestone"],
        _ => {
            return Err(ForgeHostError::InvalidRequest(
                "Unknown pull request operation.".into(),
            ));
        }
    };
    let object = input
        .as_object()
        .ok_or_else(|| ForgeHostError::InvalidRequest("Invalid pull request input.".into()))?;
    if object.keys().any(|key| !fields.contains(&key.as_str())) {
        return Err(ForgeHostError::InvalidRequest(
            "Invalid pull request input.".into(),
        ));
    }
    let invalid = || ForgeHostError::InvalidRequest("Invalid pull request input.".into());
    let mut complete = object.clone();
    complete.insert("projectId".into(), Value::String("host".into()));
    complete.insert("repository".into(), Value::String("fixture/repo".into()));
    complete.insert("number".into(), Value::from(1));
    let value = Value::Object(complete);
    macro_rules! parse {
        ($ty:ty) => {
            serde_json::from_value::<$ty>(value).map_err(|_| invalid())?
        };
    }
    let nonempty = |s: &str| !s.is_empty() && s.trim() == s;
    let body = |s: &str| !s.trim().is_empty() && s.encode_utf16().count() <= 65_536;
    let ok = match method {
        "pr.run_action" => {
            let v = parse!(goat2_contracts::PullRequestActionInput);
            if v.action == goat2_contracts::PullRequestAction::DispatchWorkflow {
                let valid_inputs = v.workflow_inputs.as_ref().is_some_and(|inputs| {
                    inputs.len() <= 10
                        && inputs.iter().all(|(key, value)| {
                            !key.is_empty()
                                && key.len() <= 100
                                && key.bytes().enumerate().all(|(index, ch)| {
                                    ch.is_ascii_alphabetic()
                                        || ch == b'_'
                                        || (index > 0 && (ch.is_ascii_digit() || ch == b'-'))
                                })
                                && value.encode_utf16().count() <= 1024
                                && !value.chars().any(char::is_control)
                        })
                });
                return if v.head_sha.as_deref().is_some_and(nonempty)
                    && v.workflow_id
                        .is_some_and(|id| id > 0 && id <= 9_007_199_254_740_991)
                    && valid_inputs
                    && object.keys().all(|key| {
                        ["action", "headSha", "workflowId", "workflowInputs"]
                            .contains(&key.as_str())
                    }) {
                    Ok(())
                } else {
                    Err(invalid())
                };
            }
            if v.workflow_id.is_some() || v.workflow_inputs.is_some() {
                return Err(invalid());
            }
            v.head_sha.as_deref().is_none_or(nonempty)
                && v.expected_stack_heads
                    .as_ref()
                    .is_none_or(|items| items.iter().all(|x| nonempty(&x.head_sha)))
                && if matches!(
                    v.action,
                    goat2_contracts::PullRequestAction::ApproveDeployment
                        | goat2_contracts::PullRequestAction::RejectDeployment
                ) {
                    v.review_id.is_none()
                        && v.head_sha.as_deref().is_some_and(nonempty)
                        && v.run_id
                            .is_some_and(|id| id > 0 && id <= 9_007_199_254_740_991)
                        && v.message
                            .as_deref()
                            .is_none_or(|s| s.encode_utf16().count() <= 1024)
                        && v.environment_ids.as_ref().is_some_and(|ids| {
                            !ids.is_empty()
                                && ids.len() <= 30
                                && ids.iter().all(|id| *id > 0 && *id <= 9_007_199_254_740_991)
                                && ids.iter().collect::<std::collections::HashSet<_>>().len()
                                    == ids.len()
                        })
                        && object.keys().all(|key| {
                            ["action", "headSha", "runId", "environmentIds", "message"]
                                .contains(&key.as_str())
                        })
                } else if v.action == goat2_contracts::PullRequestAction::DismissReview {
                    v.review_id.as_deref().is_some_and(nonempty)
                        && v.message.as_deref().is_some_and(|s| {
                            !s.trim().is_empty() && s.encode_utf16().count() <= 1024
                        })
                        && object
                            .keys()
                            .all(|key| ["action", "reviewId", "message"].contains(&key.as_str()))
                } else {
                    v.review_id.is_none() && v.message.is_none() && v.environment_ids.is_none()
                }
        }
        "pr.update" => {
            let v = parse!(goat2_contracts::PullRequestUpdateInput);
            (v.title.is_some()
                || v.body.is_some()
                || v.maintainer_can_modify.is_some()
                || v.base_ref_name.is_some())
                && v.base_ref_name.as_deref().is_none_or(|s| {
                    nonempty(s) && s.len() <= 255 && !s.chars().any(|c| c.is_control() || c == ' ')
                })
                && (v.base_ref_name.is_none()
                    || (v.title.is_none() && v.body.is_none() && v.maintainer_can_modify.is_none()))
                && v.title
                    .as_deref()
                    .is_none_or(|s| nonempty(s) && s.encode_utf16().count() <= 1024)
                && v.body
                    .as_deref()
                    .is_none_or(|s| s.encode_utf16().count() <= 65_536)
        }
        "pr.comment" => body(&parse!(goat2_contracts::PullRequestCommentInput).body),
        "pr.update_comment" => {
            let v = parse!(goat2_contracts::PullRequestCommentUpdateInput);
            use goat2_contracts::PullRequestCommentUpdateKind as Kind;
            nonempty(&v.comment_id)
                && match v.kind {
                    Kind::IssueComment | Kind::ReviewComment => body(&v.body),
                    Kind::DeleteIssueComment | Kind::DeleteReviewComment => v.body.is_empty(),
                }
        }
        "pr.submit_review" => {
            let v = parse!(goat2_contracts::PullRequestSubmitReviewInput);
            v.body.encode_utf16().count() <= 65_536
                && (v.verdict == goat2_contracts::PullRequestReviewVerdict::Approve
                    || !v.body.trim().is_empty()
                    || !v.comments.is_empty())
                && v.expected_head_sha.as_deref().is_none_or(nonempty)
                && v.revision.as_ref().is_none_or(|r| {
                    nonempty(&r.head_sha) && r.base_sha.as_deref().is_none_or(nonempty)
                })
                && v.comments.iter().all(|c| {
                    nonempty(&c.path) && c.old_path.as_deref().is_none_or(nonempty) && body(&c.body)
                })
        }
        "pr.reply_thread" => {
            let v = parse!(goat2_contracts::PullRequestThreadReplyInput);
            nonempty(&v.thread_id) && body(&v.body)
        }
        "pr.set_thread_resolution" => {
            nonempty(&parse!(goat2_contracts::PullRequestThreadResolutionInput).thread_id)
        }
        "pr.set_reaction" => parse!(goat2_contracts::PullRequestReactionInput)
            .subject_id
            .as_deref()
            .is_none_or(nonempty),
        "pr.set_file_viewed" => {
            let value = parse!(goat2_contracts::PullRequestFileViewedInput);
            !value.path.is_empty() && value.path.len() <= 4096
        }
        "pr.reviewer_candidates" => parse!(goat2_contracts::PullRequestReviewerCandidatesInput)
            .query
            .as_deref()
            .is_none_or(|s| nonempty(s) && s.encode_utf16().count() <= 100),
        "pr.request_reviewers" => {
            let v = parse!(goat2_contracts::PullRequestReviewerRequestInput);
            (1..=25).contains(&v.reviewers.len()) && v.reviewers.iter().all(|r| nonempty(&r.id))
        }
        "pr.label_candidates" | "pr.base_candidates" => true,
        "pr.set_labels" => {
            let v = parse!(goat2_contracts::PullRequestLabelChangeInput);
            (1..=25).contains(&v.labels.len()) && v.labels.iter().all(|s| nonempty(s))
        }
        "pr.assignee_candidates" => parse!(goat2_contracts::PullRequestAssigneeCandidatesInput)
            .query
            .as_deref()
            .is_none_or(|s| nonempty(s) && s.encode_utf16().count() <= 100),
        "pr.set_assignees" => {
            let v = parse!(goat2_contracts::PullRequestAssigneeChangeInput);
            (1..=25).contains(&v.assignees.len()) && v.assignees.iter().all(|s| nonempty(s))
        }
        "pr.milestone_candidates" => parse!(goat2_contracts::PullRequestMilestoneCandidatesInput)
            .query
            .as_deref()
            .is_none_or(|s| nonempty(s) && s.encode_utf16().count() <= 100),
        "pr.set_milestone" => {
            let _ = parse!(goat2_contracts::PullRequestMilestoneChangeInput);
            true
        }
        _ => false,
    };
    if ok { Ok(()) } else { Err(invalid()) }
}
