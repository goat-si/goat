//! Write admission rules ported from `apps/forge-helper/src/pr-writes.ts`.
use crate::forge::ForgeError;
use serde_json::{Map, Value};

/// The helper dispatch allow-list (`helper/scoped.rs:293-320`).
pub(crate) const WRITE_METHODS: [&str; 28] = [
    "issue.capabilities",
    "issue.candidates",
    "issue.create",
    "issue.comment",
    "issue.update",
    "issue.state",
    "pr.capabilities",
    "pr.routing_identity",
    "pr.merge_hold",
    "pr.run_action",
    "pr.update",
    "pr.comment",
    "pr.update_comment",
    "pr.submit_review",
    "pr.reply_thread",
    "pr.set_thread_resolution",
    "pr.set_reaction",
    "pr.set_file_viewed",
    "pr.reviewer_candidates",
    "pr.request_reviewers",
    "pr.label_candidates",
    "pr.base_candidates",
    "pr.set_labels",
    "pr.assignee_candidates",
    "pr.set_assignees",
    "pr.milestone_candidates",
    "pr.set_milestone",
    "pr.watch_fingerprints",
];
/// `isMutationMethod` (`pr-writes.ts:70-72`).
pub(crate) fn is_mutation_method(method: &str) -> bool {
    WRITE_METHODS.contains(&method)
        && !matches!(
            method,
            "issue.capabilities"
                | "issue.candidates"
                | "pr.capabilities"
                | "pr.routing_identity"
                | "pr.merge_hold"
                | "pr.reviewer_candidates"
                | "pr.label_candidates"
                | "pr.base_candidates"
                | "pr.assignee_candidates"
                | "pr.milestone_candidates"
                | "pr.watch_fingerprints"
        )
}

/// `failClosedPermissions` (`pr-writes.ts:8-11`).
pub(crate) fn fail_closed_permissions(mut viewer: Value) -> Value {
    if let Some(obj) = viewer.as_object_mut() {
        for key in ["labels", "editChangeRequest", "maintainerEdits"] {
            let allowed = obj.get(key) == Some(&Value::Bool(true));
            obj.insert(key.to_owned(), Value::Bool(allowed));
        }
    }
    viewer
}

/// `capabilityMetadata` (`drivers/provider-writes.ts:9-14`).
pub(crate) fn capability_metadata(detail: &Value, identity: Option<&Value>) -> Map<String, Value> {
    let mut result = Map::new();
    if let Some(value) = identity.and_then(|v| v.get("accountId")) {
        result.insert("accountId".into(), value.clone());
    }
    for key in [
        "autoMergeEnabled",
        "autoMergeMethod",
        "workflowApprovalsRequired",
    ] {
        if let Some(value) = detail.get(key) {
            result.insert(key.into(), value.clone());
        }
    }
    result
}

#[cfg(test)]
#[path = "write_rules_tests.rs"]
mod tests;

fn fields(method: &str) -> Option<&'static [&'static str]> {
    Some(match method {
        "issue.capabilities"
        | "pr.capabilities"
        | "pr.routing_identity"
        | "pr.merge_hold"
        | "pr.label_candidates"
        | "pr.base_candidates" => &[],
        "issue.candidates"
        | "pr.reviewer_candidates"
        | "pr.assignee_candidates"
        | "pr.milestone_candidates" => &["query"],
        "issue.create" | "issue.update" => &["title", "body", "labels", "assignees"],
        "issue.comment" | "pr.comment" => &["body"],
        "issue.state" => &["state", "stateReason"],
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
        "pr.update_comment" => &["commentId", "kind", "body"],
        "pr.submit_review" => &["expectedHeadSha", "verdict", "body", "comments", "revision"],
        "pr.reply_thread" => &["threadId", "body"],
        "pr.set_thread_resolution" => &["threadId", "resolved"],
        "pr.set_reaction" => &["subjectId", "content", "reacted"],
        "pr.set_file_viewed" => &["path", "viewed"],
        "pr.request_reviewers" => &["reviewers", "requested"],
        "pr.set_labels" => &["labels", "applied"],
        "pr.set_assignees" => &["assignees", "assigned"],
        "pr.set_milestone" => &["milestone"],
        "pr.watch_fingerprints" => &["items"],
        _ => return None,
    })
}
fn only(obj: &Map<String, Value>, fields: &[&str]) -> bool {
    obj.keys().all(|k| fields.contains(&k.as_str()))
}
fn txt(v: Option<&Value>, max: usize) -> bool {
    v.and_then(Value::as_str)
        .is_some_and(|s| s.encode_utf16().count() <= max)
}
fn nonempty(v: Option<&Value>, max: usize) -> bool {
    txt(v, max)
        && v.and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty() && s.trim() == s)
}
fn comment(v: Option<&Value>) -> bool {
    txt(v, 65536) && v.and_then(Value::as_str).is_some_and(|s| !s.is_empty())
}
fn one(v: Option<&Value>, options: &[&str]) -> bool {
    v.and_then(Value::as_str)
        .is_some_and(|s| options.contains(&s))
}
fn positive(v: Option<&Value>) -> bool {
    v.and_then(Value::as_f64)
        .is_some_and(|n| n > 0.0 && n <= 9_007_199_254_740_991.0 && n.fract() == 0.0)
}
fn boolean(v: Option<&Value>) -> bool {
    v.is_some_and(Value::is_boolean)
}
fn opt(m: &Map<String, Value>, k: &str, f: impl Fn(Option<&Value>) -> bool) -> bool {
    !m.contains_key(k) || f(m.get(k))
}
fn arr(v: Option<&Value>, min: usize, max: usize, f: impl FnMut(&Value) -> bool) -> bool {
    v.and_then(Value::as_array)
        .is_some_and(|a| a.len() >= min && a.len() <= max && a.iter().all(f))
}
fn position(v: &Value) -> bool {
    let Some(m) = v.as_object() else { return false };
    match m.get("kind").and_then(Value::as_str) {
        Some("added") => only(m, &["kind", "newLine"]) && positive(m.get("newLine")),
        Some("deleted") => only(m, &["kind", "oldLine"]) && positive(m.get("oldLine")),
        Some("context") => {
            only(m, &["kind", "oldLine", "newLine", "side"])
                && positive(m.get("oldLine"))
                && positive(m.get("newLine"))
                && one(m.get("side"), &["left", "right"])
        }
        _ => false,
    }
}
fn draft(v: &Value) -> bool {
    let Some(m) = v.as_object() else { return false };
    only(m, &["path", "oldPath", "position", "startPosition", "body"])
        && nonempty(m.get("path"), usize::MAX)
        && opt(m, "oldPath", |v| nonempty(v, usize::MAX))
        && m.get("position").is_some_and(position)
        && opt(m, "startPosition", |v| v.is_some_and(position))
        && comment(m.get("body"))
}
fn valid_names(v: Option<&Value>, max: usize) -> bool {
    let mut seen = std::collections::HashSet::new();
    arr(v, 0, 30, |v| {
        let Some(s) = v.as_str() else { return false };
        nonempty(Some(v), max) && !s.chars().any(char::is_control) && seen.insert(s.to_lowercase())
    })
}

/// Port of `parseWriteRequest`'s input validation (`pr-writes.ts:22-51, 140-206`).
pub(crate) fn parse_write_input(
    provider: &str,
    method: &str,
    input: &Value,
) -> Result<Map<String, Value>, ForgeError> {
    let m = input.as_object().ok_or(ForgeError::BadRequest)?;
    if !only(m, fields(method).ok_or(ForgeError::BadRequest)?) {
        return Err(ForgeError::BadRequest);
    }
    let valid = match method {
        "issue.capabilities"
        | "pr.capabilities"
        | "pr.routing_identity"
        | "pr.merge_hold"
        | "pr.label_candidates"
        | "pr.base_candidates" => true,
        "issue.candidates"
        | "pr.reviewer_candidates"
        | "pr.assignee_candidates"
        | "pr.milestone_candidates" => opt(m, "query", |v| nonempty(v, 100)),
        "issue.create" | "issue.update" => {
            provider == "github"
                && (method == "issue.update" || (m.contains_key("title") && m.contains_key("body")))
                && !m.is_empty()
                && opt(m, "title", |v| {
                    txt(v, 1024)
                        && v.and_then(Value::as_str)
                            .is_some_and(|s| !s.trim().is_empty())
                })
                && opt(m, "body", |v| txt(v, 65536))
                && opt(m, "labels", |v| valid_names(v, 256))
                && opt(m, "assignees", |v| valid_names(v, 100))
        }
        "issue.comment" => {
            provider == "github"
                && txt(m.get("body"), 65536)
                && m.get("body")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty())
        }
        "issue.state" => {
            provider == "github"
                && ((one(m.get("state"), &["open"])
                    && opt(m, "stateReason", |v| one(v, &["reopened"])))
                    || (one(m.get("state"), &["closed"])
                        && opt(m, "stateReason", |v| one(v, &["completed", "not_planned"]))))
        }
        "pr.run_action" => valid_action(m, provider),
        "pr.update" => {
            !m.is_empty()
                && opt(m, "title", |v| nonempty(v, 1024))
                && opt(m, "body", |v| txt(v, 65536))
                && opt(m, "maintainerCanModify", boolean)
                && opt(m, "baseRefName", |v| {
                    nonempty(v, 255)
                        && v.and_then(Value::as_str)
                            .is_some_and(|s| !s.bytes().any(|b| b <= 32 || b == 127))
                })
                && (!m.contains_key("baseRefName") || m.len() == 1)
        }
        "pr.comment" => comment(m.get("body")),
        "pr.update_comment" => {
            nonempty(m.get("commentId"), usize::MAX)
                && ((one(m.get("kind"), &["issue-comment", "review-comment"])
                    && comment(m.get("body")))
                    || (one(
                        m.get("kind"),
                        &["delete-issue-comment", "delete-review-comment"],
                    ) && m.get("body").and_then(Value::as_str) == Some("")
                        && provider == "github"))
        }
        "pr.submit_review" => {
            opt(m, "expectedHeadSha", |v| nonempty(v, usize::MAX))
                && one(m.get("verdict"), &["comment", "approve", "request-changes"])
                && txt(m.get("body"), 65536)
                && arr(m.get("comments"), 0, usize::MAX, draft)
                && opt(m, "revision", |v| {
                    v.and_then(Value::as_object).is_some_and(|r| {
                        only(r, &["baseSha", "headSha"])
                            && nonempty(r.get("headSha"), usize::MAX)
                            && opt(r, "baseSha", |v| nonempty(v, usize::MAX))
                    })
                })
        }
        "pr.reply_thread" => nonempty(m.get("threadId"), usize::MAX) && comment(m.get("body")),
        "pr.set_thread_resolution" => {
            nonempty(m.get("threadId"), usize::MAX) && boolean(m.get("resolved"))
        }
        "pr.set_reaction" => {
            opt(m, "subjectId", |v| nonempty(v, usize::MAX))
                && one(
                    m.get("content"),
                    &[
                        "thumbs-up",
                        "thumbs-down",
                        "laugh",
                        "hooray",
                        "confused",
                        "heart",
                        "rocket",
                        "eyes",
                    ],
                )
                && boolean(m.get("reacted"))
        }
        "pr.set_file_viewed" => {
            txt(m.get("path"), 4096)
                && m.get("path")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty())
                && boolean(m.get("viewed"))
        }
        "pr.request_reviewers" => {
            arr(m.get("reviewers"), 1, 25, |v| {
                v.as_object().is_some_and(|r| {
                    only(r, &["id", "kind"])
                        && nonempty(r.get("id"), usize::MAX)
                        && one(r.get("kind"), &["user", "team"])
                })
            }) && boolean(m.get("requested"))
        }
        "pr.set_labels" => {
            arr(m.get("labels"), 1, 25, |v| nonempty(Some(v), usize::MAX))
                && boolean(m.get("applied"))
        }
        "pr.set_assignees" => {
            arr(m.get("assignees"), 1, 25, |v| nonempty(Some(v), 512)) && boolean(m.get("assigned"))
        }
        "pr.set_milestone" => m.get("milestone").is_some_and(|v| {
            v.is_null()
                || (positive(Some(v)) && v.as_f64().is_some_and(|n| n <= f64::from(u32::MAX)))
        }),
        "pr.watch_fingerprints" => arr(m.get("items"), 1, 10, |v| {
            v.as_object().is_some_and(|r| {
                only(r, &["repository", "number"])
                    && positive(r.get("number"))
                    && r.get("number")
                        .and_then(Value::as_f64)
                        .is_some_and(|n| n <= f64::from(i32::MAX))
                    && r.get("repository")
                        .and_then(Value::as_str)
                        .is_some_and(|s| {
                            let p: Vec<_> = s.split('/').collect();
                            p.len() == 2
                                && p.iter().all(|s| {
                                    !s.is_empty()
                                        && s.len() <= 100
                                        && *s != "."
                                        && *s != ".."
                                        && s.bytes().all(|b| {
                                            b.is_ascii_alphanumeric() || b"_.-".contains(&b)
                                        })
                                })
                        })
            })
        }),
        _ => false,
    };
    if !valid {
        return Err(ForgeError::BadRequest);
    }
    if method == "pr.run_action" {
        let action = m.get("action").and_then(Value::as_str).unwrap_or("");
        if action == "dispatch-workflow" {
            if provider != "github"
                || !nonempty(m.get("headSha"), usize::MAX)
                || !positive(m.get("workflowId"))
                || !m
                    .get("workflowInputs")
                    .and_then(Value::as_object)
                    .is_some_and(|o| {
                        o.len() <= 10
                            && o.iter().all(|(k, v)| {
                                let mut b = k.bytes();
                                k.len() <= 100
                                    && b.next()
                                        .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
                                    && b.all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
                                    && txt(Some(v), 1024)
                            })
                    })
                || !only(m, &["action", "headSha", "workflowId", "workflowInputs"])
            {
                return Err(ForgeError::BadRequest);
            }
        } else if m.contains_key("workflowId") || m.contains_key("workflowInputs") {
            return Err(ForgeError::BadRequest);
        }
        if matches!(action, "approve-deployment" | "reject-deployment") {
            if !nonempty(m.get("headSha"), usize::MAX)
                || !positive(m.get("runId"))
                || !only(
                    m,
                    &["action", "headSha", "runId", "environmentIds", "message"],
                )
            {
                return Err(ForgeError::BadRequest);
            }
        } else if action == "cancel-workflow-run" {
            if !nonempty(m.get("headSha"), usize::MAX)
                || !positive(m.get("runId"))
                || !only(m, &["action", "headSha", "runId"])
            {
                return Err(ForgeError::BadRequest);
            }
        } else if m.contains_key("runId") {
            return Err(ForgeError::BadRequest);
        }
        if action == "rerun-failed-checks"
            && (!nonempty(m.get("headSha"), usize::MAX)
                || ["stackNumber", "mergeMethod", "updateMethod"]
                    .iter()
                    .any(|k| m.contains_key(*k)))
        {
            return Err(ForgeError::BadRequest);
        }
        if matches!(
            action,
            "rerun-all-checks" | "enqueue-merge-queue" | "dequeue-merge-queue"
        ) && (!nonempty(m.get("headSha"), usize::MAX) || !only(m, &["action", "headSha"]))
        {
            return Err(ForgeError::BadRequest);
        }
        if m.contains_key("headSha")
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
            ) || m.contains_key("stackNumber"))
        {
            return Err(ForgeError::WritePrecondition);
        }
    }
    if method == "pr.submit_review" && m.contains_key("revision") && provider != "github" {
        return Err(ForgeError::WritePrecondition);
    }
    Ok(m.clone())
}
fn valid_action(m: &Map<String, Value>, provider: &str) -> bool {
    if !one(
        m.get("action"),
        &[
            "merge",
            "ready",
            "draft",
            "close",
            "reopen",
            "delete-branch",
            "update-branch",
            "enable-auto-merge",
            "disable-auto-merge",
            "revert",
            "approve-workflows",
            "rerun-failed-checks",
            "cancel-workflow-run",
            "dismiss-review",
            "rerun-all-checks",
            "enqueue-merge-queue",
            "dequeue-merge-queue",
            "dispatch-workflow",
            "approve-deployment",
            "reject-deployment",
        ],
    ) || !opt(m, "headSha", |v| nonempty(v, usize::MAX))
        || !opt(m, "mergeMethod", |v| {
            one(v, &["merge", "squash", "rebase", "fast-forward"])
        })
        || !opt(m, "updateMethod", |v| one(v, &["merge", "rebase"]))
        || !opt(m, "stackNumber", positive)
        || !opt(m, "runId", positive)
        || !opt(m, "replyWithSummary", |v| v == Some(&Value::Bool(true)))
        || !opt(m, "expectedStackHeads", |v| {
            arr(v, 0, usize::MAX, |v| {
                v.as_object().is_some_and(|r| {
                    only(r, &["number", "headSha"])
                        && positive(r.get("number"))
                        && nonempty(r.get("headSha"), usize::MAX)
                })
            })
        })
    {
        return false;
    }
    match m.get("action").and_then(Value::as_str) {
        Some("dismiss-review") => {
            provider == "github"
                && nonempty(m.get("reviewId"), usize::MAX)
                && txt(m.get("message"), 1024)
                && m.get("message")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty())
                && only(m, &["action", "reviewId", "message"])
        }
        Some("approve-deployment" | "reject-deployment") => {
            let mut seen = std::collections::HashSet::new();
            provider == "github"
                && !m.contains_key("reviewId")
                && opt(m, "message", |v| txt(v, 1024))
                && arr(m.get("environmentIds"), 1, 30, |v| {
                    positive(Some(v)) && seen.insert(v.as_f64().map(|n| n as u64))
                })
        }
        _ => {
            !m.contains_key("reviewId")
                && !m.contains_key("message")
                && !m.contains_key("environmentIds")
        }
    }
}
