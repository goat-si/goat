//! The helper's write boundary for a GitLab credential (`apps/forge-helper/src/pr-writes.ts`
//! `parseWriteRequest`, `isMutationMethod`, `isWriteResult` and `server.ts` dispatch), in the order
//! the host saw it: the Rust frame checks (`helper/scoped.rs`), then the helper's own parse, whose
//! `bad_request` reaches the host as `Transport` (`helper/receive.rs`).

use serde_json::Value;

use super::mapping::MrKey;
use super::model::Obj;
use crate::forge::ForgeError;

const METHODS: &[(&str, &[&str])] = &[
    ("issue.capabilities", &[]),
    ("issue.candidates", &["query"]),
    ("issue.create", &["title", "body", "labels", "assignees"]),
    ("issue.comment", &["body"]),
    ("issue.update", &["title", "body", "labels", "assignees"]),
    ("issue.state", &["state", "stateReason"]),
    ("pr.capabilities", &[]),
    ("pr.routing_identity", &[]),
    ("pr.merge_hold", &[]),
    (
        "pr.run_action",
        &[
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
    ),
    (
        "pr.update",
        &["title", "body", "maintainerCanModify", "baseRefName"],
    ),
    ("pr.comment", &["body"]),
    ("pr.update_comment", &["commentId", "kind", "body"]),
    (
        "pr.submit_review",
        &["expectedHeadSha", "verdict", "body", "comments", "revision"],
    ),
    ("pr.reply_thread", &["threadId", "body"]),
    ("pr.set_thread_resolution", &["threadId", "resolved"]),
    ("pr.set_reaction", &["subjectId", "content", "reacted"]),
    ("pr.set_file_viewed", &["path", "viewed"]),
    ("pr.reviewer_candidates", &["query"]),
    ("pr.request_reviewers", &["reviewers", "requested"]),
    ("pr.label_candidates", &[]),
    ("pr.base_candidates", &[]),
    ("pr.set_labels", &["labels", "applied"]),
    ("pr.assignee_candidates", &["query"]),
    ("pr.set_assignees", &["assignees", "assigned"]),
    ("pr.milestone_candidates", &["query"]),
    ("pr.set_milestone", &["milestone"]),
    ("pr.watch_fingerprints", &["items"]),
];

const READ_ONLY: &[&str] = &[
    "issue.capabilities",
    "issue.candidates",
    "pr.capabilities",
    "pr.routing_identity",
    "pr.merge_hold",
    "pr.reviewer_candidates",
    "pr.label_candidates",
    "pr.base_candidates",
    "pr.assignee_candidates",
    "pr.milestone_candidates",
    "pr.watch_fingerprints",
];

const ACTIONS: &[&str] = &[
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
];

const REACTIONS: &[&str] = &[
    "thumbs-up",
    "thumbs-down",
    "laugh",
    "hooray",
    "confused",
    "heart",
    "rocket",
    "eyes",
];

/// A method the host may send (`helper/scoped.rs` `dispatch_pr_write`).
pub(crate) fn is_known(method: &str) -> bool {
    METHODS.iter().any(|(name, _)| *name == method)
}

/// `isMutationMethod`.
pub(crate) fn is_mutation(method: &str) -> bool {
    is_known(method) && !READ_ONLY.contains(&method)
}

fn utf16_len(value: &str) -> usize {
    value.encode_utf16().count()
}
fn text(value: Option<&Value>, max: usize) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|v| utf16_len(v) <= max)
}
fn nonempty_max(value: Option<&Value>, max: usize) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|v| !v.is_empty() && v == v.trim() && utf16_len(v) <= max)
}
fn nonempty(value: Option<&Value>) -> bool {
    nonempty_max(value, usize::MAX)
}
fn comment(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|v| !v.is_empty() && utf16_len(v) <= 65_536)
}
fn one_of(value: Option<&Value>, values: &[&str]) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|v| values.contains(&v))
}
fn boolean(value: Option<&Value>) -> bool {
    value.is_some_and(Value::is_boolean)
}
/// `Number.isSafeInteger(v) && v > 0`.
fn positive(value: Option<&Value>) -> bool {
    value.is_some_and(|v| {
        v.as_u64()
            .is_some_and(|n| n > 0 && n <= 9_007_199_254_740_991)
            || v.as_f64()
                .is_some_and(|f| f.fract() == 0.0 && f >= 1.0 && f <= 9_007_199_254_740_991.0)
    })
}
fn optional(input: &Obj, key: &str, check: impl Fn(Option<&Value>) -> bool) -> bool {
    !input.contains_key(key) || check(input.get(key))
}
fn only(value: &Obj, keys: &[&str]) -> bool {
    value.keys().all(|key| keys.contains(&key.as_str()))
}
fn has(input: &Obj, key: &str) -> bool {
    input.contains_key(key)
}

fn position(value: Option<&Value>) -> bool {
    let Some(value) = value.and_then(Value::as_object) else {
        return false;
    };
    match value.get("kind").and_then(Value::as_str) {
        Some("added") => only(value, &["kind", "newLine"]) && positive(value.get("newLine")),
        Some("deleted") => only(value, &["kind", "oldLine"]) && positive(value.get("oldLine")),
        Some("context") => {
            only(value, &["kind", "oldLine", "newLine", "side"])
                && positive(value.get("oldLine"))
                && positive(value.get("newLine"))
                && one_of(value.get("side"), &["left", "right"])
        }
        _ => false,
    }
}

fn draft(value: &Value) -> bool {
    let Some(value) = value.as_object() else {
        return false;
    };
    only(
        value,
        &["path", "oldPath", "position", "startPosition", "body"],
    ) && nonempty(value.get("path"))
        && optional(value, "oldPath", nonempty)
        && position(value.get("position"))
        && optional(value, "startPosition", position)
        && comment(value.get("body"))
}

fn array_of(value: Option<&Value>, min: usize, max: usize, item: impl Fn(&Value) -> bool) -> bool {
    value
        .and_then(Value::as_array)
        .is_some_and(|items| (min..=max).contains(&items.len()) && items.iter().all(item))
}

/// The method's own field rules for a GitLab credential (GitHub-only shapes are invalid here).
fn valid(method: &str, input: &Obj) -> bool {
    let query = |input: &Obj| optional(input, "query", |v| nonempty_max(v, 100));
    match method {
        "issue.capabilities"
        | "pr.capabilities"
        | "pr.routing_identity"
        | "pr.merge_hold"
        | "pr.label_candidates"
        | "pr.base_candidates" => true,
        "issue.candidates"
        | "pr.reviewer_candidates"
        | "pr.assignee_candidates"
        | "pr.milestone_candidates" => query(input),
        // `validIssueWrite` needs a GitHub credential.
        "issue.create" | "issue.comment" | "issue.update" | "issue.state" => false,
        "pr.run_action" => {
            one_of(input.get("action"), ACTIONS)
                && optional(input, "headSha", nonempty)
                && optional(input, "mergeMethod", |v| {
                    one_of(v, &["merge", "squash", "rebase", "fast-forward"])
                })
                && optional(input, "updateMethod", |v| one_of(v, &["merge", "rebase"]))
                && optional(input, "stackNumber", positive)
                && optional(input, "expectedStackHeads", |v| {
                    array_of(v, 0, usize::MAX, |item| {
                        item.as_object().is_some_and(|item| {
                            only(item, &["number", "headSha"])
                                && positive(item.get("number"))
                                && nonempty(item.get("headSha"))
                        })
                    })
                })
                && optional(input, "replyWithSummary", |v| v == Some(&Value::Bool(true)))
                && optional(input, "runId", positive)
                // dismiss-review and deployment reviews need GitHub; every other action takes none
                // of their fields.
                && !one_of(
                    input.get("action"),
                    &["dismiss-review", "approve-deployment", "reject-deployment"],
                )
                && !has(input, "reviewId")
                && !has(input, "message")
                && !has(input, "environmentIds")
        }
        "pr.update" => {
            optional(input, "title", |v| nonempty_max(v, 1024))
                && optional(input, "body", |v| text(v, 65_536))
                && optional(input, "maintainerCanModify", boolean)
                && optional(input, "baseRefName", |v| {
                    nonempty_max(v, 255)
                        && v.and_then(Value::as_str)
                            .is_some_and(|s| !s.chars().any(|c| c <= '\u{20}' || c == '\u{7f}'))
                })
                && (!has(input, "baseRefName") || input.len() == 1)
                && !input.is_empty()
        }
        "pr.comment" => comment(input.get("body")),
        "pr.update_comment" => {
            nonempty(input.get("commentId"))
                && one_of(input.get("kind"), &["issue-comment", "review-comment"])
                && comment(input.get("body"))
        }
        "pr.submit_review" => {
            optional(input, "expectedHeadSha", nonempty)
                && one_of(
                    input.get("verdict"),
                    &["comment", "approve", "request-changes"],
                )
                && text(input.get("body"), 65_536)
                && array_of(input.get("comments"), 0, usize::MAX, draft)
                && optional(input, "revision", |v| {
                    v.and_then(Value::as_object).is_some_and(|r| {
                        only(r, &["baseSha", "headSha"])
                            && nonempty(r.get("headSha"))
                            && optional(r, "baseSha", nonempty)
                    })
                })
        }
        "pr.reply_thread" => nonempty(input.get("threadId")) && comment(input.get("body")),
        "pr.set_thread_resolution" => {
            nonempty(input.get("threadId")) && boolean(input.get("resolved"))
        }
        "pr.set_reaction" => {
            optional(input, "subjectId", nonempty)
                && one_of(input.get("content"), REACTIONS)
                && boolean(input.get("reacted"))
        }
        "pr.set_file_viewed" => {
            input
                .get("path")
                .and_then(Value::as_str)
                .is_some_and(|p| !p.is_empty() && utf16_len(p) <= 4096)
                && boolean(input.get("viewed"))
        }
        "pr.request_reviewers" => {
            array_of(input.get("reviewers"), 1, 25, |v| {
                v.as_object().is_some_and(|r| {
                    only(r, &["id", "kind"])
                        && nonempty(r.get("id"))
                        && one_of(r.get("kind"), &["user", "team"])
                })
            }) && boolean(input.get("requested"))
        }
        "pr.set_labels" => {
            array_of(input.get("labels"), 1, 25, |v| nonempty(Some(v)))
                && boolean(input.get("applied"))
        }
        "pr.set_assignees" => {
            array_of(input.get("assignees"), 1, 25, |v| {
                nonempty_max(Some(v), 512)
            }) && boolean(input.get("assigned"))
        }
        "pr.set_milestone" => input.get("milestone").is_some_and(|v| {
            v.is_null() || (positive(Some(v)) && v.as_f64().is_some_and(|n| n <= 4_294_967_295.0))
        }),
        "pr.watch_fingerprints" => array_of(input.get("items"), 1, 10, |item| {
            item.as_object().is_some_and(|item| {
                only(item, &["repository", "number"])
                    && item
                        .get("repository")
                        .and_then(Value::as_str)
                        .is_some_and(|r| {
                            let parts: Vec<&str> = r.split('/').collect();
                            parts.len() == 2
                                && parts.iter().all(|part| {
                                    (1..=100).contains(&part.len())
                                        && *part != "."
                                        && *part != ".."
                                        && part.bytes().all(|b| {
                                            b.is_ascii_alphanumeric()
                                                || matches!(b, b'_' | b'.' | b'-')
                                        })
                                })
                        })
                    && positive(item.get("number"))
                    && item
                        .get("number")
                        .and_then(Value::as_f64)
                        .is_some_and(|n| n <= 2_147_483_647.0)
            })
        }),
        _ => false,
    }
}

/// The input a GitLab write runs with, or the refusal the host saw from the helper path.
pub(crate) fn admit(method: &str, input: &Value) -> Result<Obj, ForgeError> {
    let Some((_, fields)) = METHODS.iter().find(|(name, _)| *name == method) else {
        return Err(ForgeError::BadRequest);
    };
    let input = input.as_object().ok_or(ForgeError::BadRequest)?;
    if [
        "cwd",
        "host",
        "repository",
        "number",
        "credential",
        "pauses",
    ]
    .iter()
    .any(|key| input.contains_key(*key))
    {
        return Err(ForgeError::BadRequest);
    }
    // The helper's `bad_request`.
    if !only(input, fields) || !valid(method, input) {
        return Err(ForgeError::Transport);
    }
    if method == "pr.run_action" {
        let action = input.get("action").and_then(Value::as_str).unwrap_or("");
        let keys_within = |keys: &[&str]| input.keys().all(|key| keys.contains(&key.as_str()));
        let bad = match action {
            // Needs a GitHub credential.
            "dispatch-workflow" => true,
            "cancel-workflow-run" => {
                !nonempty(input.get("headSha"))
                    || !input.get("runId").is_some_and(Value::is_number)
                    || !keys_within(&["action", "headSha", "runId"])
            }
            "rerun-failed-checks" => {
                !nonempty(input.get("headSha"))
                    || has(input, "stackNumber")
                    || has(input, "mergeMethod")
                    || has(input, "updateMethod")
                    || has(input, "runId")
                    || has(input, "workflowId")
                    || has(input, "workflowInputs")
            }
            "rerun-all-checks" | "enqueue-merge-queue" | "dequeue-merge-queue" => {
                !nonempty(input.get("headSha")) || !keys_within(&["action", "headSha"])
            }
            _ => has(input, "workflowId") || has(input, "workflowInputs") || has(input, "runId"),
        };
        if bad {
            return Err(ForgeError::Transport);
        }
        let pinned = [
            "merge",
            "enable-auto-merge",
            "rerun-failed-checks",
            "cancel-workflow-run",
            "rerun-all-checks",
            "enqueue-merge-queue",
            "dequeue-merge-queue",
            "dispatch-workflow",
            "approve-deployment",
            "reject-deployment",
        ];
        if has(input, "headSha") && (!pinned.contains(&action) || has(input, "stackNumber")) {
            return Err(ForgeError::WritePrecondition);
        }
    }
    // v1 refuses revision-specific reviews outside GitHub.
    if method == "pr.submit_review" && has(input, "revision") {
        return Err(ForgeError::WritePrecondition);
    }
    // `server.ts` dispatch: GitHub-only methods.
    if method.starts_with("issue.")
        || matches!(
            method,
            "pr.assignee_candidates"
                | "pr.set_assignees"
                | "pr.milestone_candidates"
                | "pr.set_milestone"
                | "pr.watch_fingerprints"
        )
    {
        return Err(ForgeError::Unavailable);
    }
    Ok(input.clone())
}

fn strings(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_array)
        .is_some_and(|items| items.iter().all(Value::is_string))
}
fn nullable_string(value: &Obj, key: &str) -> bool {
    value.get(key).is_some_and(|v| v.is_null() || v.is_string())
}

fn capabilities_ok(v: &Value) -> bool {
    let Some(v) = v.as_object() else {
        return false;
    };
    let keys = [
        "diff",
        "comment",
        "actions",
        "mergeMethods",
        "expectedHeadMergeMethods",
        "deleteBranch",
        "deleteComment",
        "updateMethods",
        "search",
        "reactions",
        "viewedFiles",
        "review",
        "reviewers",
        "edit",
        "stacks",
        "stackActions",
        "labels",
        "assignees",
        "milestone",
        "mentions",
        "referenceSigils",
        "checksAlwaysReport",
        "withheldFileDiff",
        "workflowRuns",
    ];
    let (Some(review), Some(reviewers)) = (
        v.get("review").and_then(Value::as_object),
        v.get("reviewers").and_then(Value::as_object),
    ) else {
        return false;
    };
    only(v, &keys)
        && boolean(v.get("diff"))
        && boolean(v.get("comment"))
        && strings(v.get("actions"))
        && strings(v.get("mergeMethods"))
        && boolean(v.get("search"))
        && only(
            review,
            &[
                "inlineComment",
                "rangeComment",
                "reply",
                "resolve",
                "verdicts",
            ],
        )
        && boolean(review.get("inlineComment"))
        && optional(review, "rangeComment", boolean)
        && boolean(review.get("reply"))
        && boolean(review.get("resolve"))
        && strings(review.get("verdicts"))
        && only(
            reviewers,
            &["request", "listCandidates", "searchCandidates"],
        )
        && boolean(reviewers.get("request"))
        && boolean(reviewers.get("listCandidates"))
        && optional(reviewers, "searchCandidates", boolean)
        && [
            "expectedHeadMergeMethods",
            "updateMethods",
            "referenceSigils",
        ]
        .iter()
        .all(|k| optional(v, k, strings))
        && [
            "deleteBranch",
            "deleteComment",
            "reactions",
            "stacks",
            "stackActions",
            "labels",
            "assignees",
            "milestone",
            "mentions",
            "checksAlwaysReport",
            "withheldFileDiff",
            "workflowRuns",
        ]
        .iter()
        .all(|k| optional(v, k, boolean))
        && optional(v, "viewedFiles", |x| one_of(x, &["host", "environment"]))
        && optional(v, "edit", |x| {
            x.and_then(Value::as_object).is_some_and(|e| {
                only(e, &["changeRequest", "comment", "maintainerEdits"])
                    && boolean(e.get("changeRequest"))
                    && boolean(e.get("comment"))
                    && optional(e, "maintainerEdits", boolean)
            })
        })
}

fn permissions_ok(v: &Value) -> bool {
    let Some(v) = v.as_object() else {
        return false;
    };
    only(
        v,
        &[
            "stackRebase",
            "actions",
            "comment",
            "resolve",
            "verdicts",
            "requestReviewers",
            "updateMethods",
            "labels",
            "assignees",
            "milestone",
            "editChangeRequest",
            "maintainerEdits",
        ],
    ) && strings(v.get("actions"))
        && boolean(v.get("comment"))
        && boolean(v.get("resolve"))
        && strings(v.get("verdicts"))
        && boolean(v.get("requestReviewers"))
        && [
            "stackRebase",
            "labels",
            "assignees",
            "milestone",
            "editChangeRequest",
            "maintainerEdits",
        ]
        .iter()
        .all(|k| optional(v, k, boolean))
        && optional(v, "updateMethods", strings)
}

fn reviewer_ok(v: &Value) -> bool {
    v.as_object().is_some_and(|v| {
        only(
            v,
            &[
                "id",
                "kind",
                "isRequested",
                "login",
                "name",
                "avatarUrl",
                "isBot",
            ],
        ) && nonempty(v.get("id"))
            && one_of(v.get("kind"), &["user", "team"])
            && boolean(v.get("isRequested"))
            && nonempty(v.get("login"))
            && nullable_string(v, "name")
            && nullable_string(v, "avatarUrl")
            && optional(v, "isBot", boolean)
    })
}

fn label_ok(v: &Value) -> bool {
    v.as_object().is_some_and(|v| {
        only(v, &["name", "color", "description", "isApplied"])
            && nonempty(v.get("name"))
            && nullable_string(v, "color")
            && nullable_string(v, "description")
            && boolean(v.get("isApplied"))
    })
}

/// `isWriteResult` for the methods a GitLab credential reaches, plus `server.ts`'s check that a
/// `pr.run_action` summary names the requested pull request.
pub(crate) fn is_write_result(method: &str, result: &Value, key: &MrKey) -> bool {
    let Some(object) = result.as_object() else {
        return false;
    };
    match method {
        "pr.merge_hold" => {
            only(object, &["reason"])
                && object.get("reason").is_some_and(|r| {
                    r.is_null() || one_of(Some(r), &["draft", "label", "description"])
                })
        }
        "pr.capabilities" => {
            only(
                object,
                &[
                    "capabilities",
                    "viewerPermissions",
                    "accountId",
                    "autoMergeEnabled",
                    "autoMergeMethod",
                    "workflowApprovalsRequired",
                ],
            ) && object.get("capabilities").is_some_and(capabilities_ok)
                && object.get("viewerPermissions").is_some_and(permissions_ok)
                && optional(object, "accountId", |v| nonempty_max(v, 512))
                && optional(object, "autoMergeEnabled", boolean)
                && optional(object, "autoMergeMethod", |v| {
                    one_of(v, &["merge", "squash", "rebase", "fast-forward"])
                })
                && optional(object, "workflowApprovalsRequired", |v| {
                    v.and_then(Value::as_u64)
                        .is_some_and(|n| n <= 4_294_967_295)
                })
        }
        "pr.reviewer_candidates" | "pr.label_candidates" => {
            let check = if method == "pr.reviewer_candidates" {
                reviewer_ok
            } else {
                label_ok
            };
            only(object, &["candidates", "truncated"])
                && array_of(object.get("candidates"), 0, usize::MAX, check)
                && boolean(object.get("truncated"))
        }
        "pr.run_action" => {
            only(object, &["summary"])
                && object.get("summary").is_none_or(|summary| {
                    summary["host"] == Value::String(key.host.clone())
                        && summary["repository"] == Value::String(key.repository.clone())
                        && summary["number"] == Value::from(key.number)
                })
        }
        _ => object.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_frame_and_helper_refusals_keep_their_order() {
        assert_eq!(admit("pr.nope", &json!({})), Err(ForgeError::BadRequest));
        assert_eq!(
            admit("pr.comment", &json!({"cwd": "/x", "body": "a"})),
            Err(ForgeError::BadRequest)
        );
        assert_eq!(
            admit("pr.comment", &json!({"body": ""})),
            Err(ForgeError::Transport)
        );
        assert_eq!(
            admit("pr.comment", &json!({"body": "a", "extra": 1})),
            Err(ForgeError::Transport)
        );
        assert_eq!(
            admit("issue.create", &json!({"title": "t"})),
            Err(ForgeError::Transport)
        );
        assert_eq!(
            admit("issue.capabilities", &json!({})),
            Err(ForgeError::Unavailable)
        );
        assert_eq!(
            admit(
                "pr.set_assignees",
                &json!({"assignees": ["a"], "assigned": true})
            ),
            Err(ForgeError::Unavailable)
        );
        assert_eq!(
            admit(
                "pr.run_action",
                &json!({"action": "close", "headSha": "abc"})
            ),
            Err(ForgeError::WritePrecondition)
        );
        assert!(
            admit(
                "pr.run_action",
                &json!({"action": "merge", "headSha": "abc", "mergeMethod": "squash"})
            )
            .is_ok()
        );
        assert_eq!(
            admit(
                "pr.submit_review",
                &json!({"verdict": "comment", "body": "", "comments": [], "revision": {"headSha": "a"}})
            ),
            Err(ForgeError::WritePrecondition)
        );
        assert!(admit("pr.submit_review", &json!({"verdict": "comment", "body": "", "comments": [
            {"path": "a.rs", "position": {"kind": "context", "oldLine": 1, "newLine": 2, "side": "left"}, "body": "x"}
        ]})).is_ok());
        assert!(is_mutation("pr.comment"));
        assert!(!is_mutation("pr.capabilities"));
    }

    #[test]
    fn results_are_closed_shapes() {
        let key = MrKey {
            host: "g.test".into(),
            repository: "a/b".into(),
            number: 7,
        };
        assert!(is_write_result("pr.comment", &json!({}), &key));
        assert!(!is_write_result("pr.comment", &json!({"x": 1}), &key));
        assert!(is_write_result(
            "pr.merge_hold",
            &json!({"reason": null}),
            &key
        ));
        assert!(!is_write_result(
            "pr.run_action",
            &json!({"summary": {"host": "g.test", "repository": "a/b", "number": 8}}),
            &key
        ));
        assert!(is_write_result(
            "pr.label_candidates",
            &json!({"candidates": [{"name": "x", "color": null, "description": null, "isApplied": false}], "truncated": false}),
            &key
        ));
    }
}
