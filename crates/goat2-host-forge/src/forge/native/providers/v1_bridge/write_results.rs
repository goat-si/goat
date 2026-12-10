//! `isWriteResult` (`apps/forge-helper/src/pr-writes.ts:77-130`): the closed shape a write's
//! answer must have before it leaves the backend.

use serde_json::{Map, Value};

fn len16(value: &str) -> usize {
    value.encode_utf16().count()
}
fn text(value: &Value, max: usize) -> bool {
    value.as_str().is_some_and(|v| len16(v) <= max)
}
fn nonempty(value: &Value, max: usize) -> bool {
    value
        .as_str()
        .is_some_and(|v| !v.is_empty() && len16(v) <= max && v == v.trim())
}
fn boolean(value: &Value) -> bool {
    value.is_boolean()
}
fn strings(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|items| items.iter().all(Value::is_string))
}
fn nullable_string(value: Option<&Value>) -> bool {
    value.is_some_and(|v| v.is_null() || v.is_string())
}
fn one_of(value: &Value, values: &[&str]) -> bool {
    value.as_str().is_some_and(|v| values.contains(&v))
}
fn positive(value: &Value) -> bool {
    value
        .as_u64()
        .is_some_and(|v| v > 0 && v <= 9_007_199_254_740_991)
}
fn only(object: &Map<String, Value>, keys: &[&str]) -> bool {
    object.keys().all(|key| keys.contains(&key.as_str()))
}
fn optional(object: &Map<String, Value>, key: &str, check: impl Fn(&Value) -> bool) -> bool {
    object.get(key).is_none_or(check)
}

/// `capabilities` (`pr-writes.ts:102-110`).
fn capabilities(value: &Value) -> bool {
    let Some(v) = value.as_object() else {
        return false;
    };
    let allowed = [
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
    let field = |key: &str| v.get(key).unwrap_or(&Value::Null);
    if !only(v, &allowed)
        || !boolean(field("diff"))
        || !boolean(field("comment"))
        || !strings(field("actions"))
        || !strings(field("mergeMethods"))
        || !boolean(field("search"))
    {
        return false;
    }
    let (Some(review), Some(reviewers)) =
        (field("review").as_object(), field("reviewers").as_object())
    else {
        return false;
    };
    let rfield = |key: &str| review.get(key).unwrap_or(&Value::Null);
    let pfield = |key: &str| reviewers.get(key).unwrap_or(&Value::Null);
    only(
        review,
        &[
            "inlineComment",
            "rangeComment",
            "reply",
            "resolve",
            "verdicts",
        ],
    ) && boolean(rfield("inlineComment"))
        && optional(review, "rangeComment", boolean)
        && boolean(rfield("reply"))
        && boolean(rfield("resolve"))
        && strings(rfield("verdicts"))
        && only(
            reviewers,
            &["request", "listCandidates", "searchCandidates"],
        )
        && boolean(pfield("request"))
        && boolean(pfield("listCandidates"))
        && optional(reviewers, "searchCandidates", boolean)
        && [
            "expectedHeadMergeMethods",
            "updateMethods",
            "referenceSigils",
        ]
        .iter()
        .all(|key| optional(v, key, strings))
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
        .all(|key| optional(v, key, boolean))
        && optional(v, "viewedFiles", |x| one_of(x, &["host", "environment"]))
        && optional(v, "edit", |x| {
            x.as_object().is_some_and(|edit| {
                only(edit, &["changeRequest", "comment", "maintainerEdits"])
                    && edit.get("changeRequest").is_some_and(boolean)
                    && edit.get("comment").is_some_and(boolean)
                    && optional(edit, "maintainerEdits", boolean)
            })
        })
}

/// `permissions` (`pr-writes.ts:111-115`).
fn permissions(value: &Value) -> bool {
    let Some(v) = value.as_object() else {
        return false;
    };
    let field = |key: &str| v.get(key).unwrap_or(&Value::Null);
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
    ) && strings(field("actions"))
        && boolean(field("comment"))
        && boolean(field("resolve"))
        && strings(field("verdicts"))
        && boolean(field("requestReviewers"))
        && [
            "stackRebase",
            "labels",
            "assignees",
            "milestone",
            "editChangeRequest",
            "maintainerEdits",
        ]
        .iter()
        .all(|key| optional(v, key, boolean))
        && optional(v, "updateMethods", strings)
}

fn assignee(value: &Value) -> bool {
    value.as_object().is_some_and(|v| {
        only(v, &["id", "login", "name", "avatarUrl", "isAssigned"])
            && v.get("id").is_some_and(|x| nonempty(x, usize::MAX))
            && v.get("login").is_some_and(|x| nonempty(x, usize::MAX))
            && nullable_string(v.get("name"))
            && nullable_string(v.get("avatarUrl"))
            && v.get("isAssigned").is_some_and(boolean)
    })
}

fn reviewer(value: &Value) -> bool {
    value.as_object().is_some_and(|v| {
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
        ) && v.get("id").is_some_and(|x| nonempty(x, usize::MAX))
            && v.get("kind").is_some_and(|x| one_of(x, &["user", "team"]))
            && v.get("isRequested").is_some_and(boolean)
            && v.get("login").is_some_and(|x| nonempty(x, usize::MAX))
            && nullable_string(v.get("name"))
            && nullable_string(v.get("avatarUrl"))
            && optional(v, "isBot", boolean)
    })
}

fn label(value: &Value) -> bool {
    value.as_object().is_some_and(|v| {
        only(v, &["name", "color", "description", "isApplied"])
            && v.get("name").is_some_and(|x| nonempty(x, usize::MAX))
            && nullable_string(v.get("color"))
            && nullable_string(v.get("description"))
            && v.get("isApplied").is_some_and(boolean)
    })
}

/// `isMilestone` (`validation.ts:59-63`).
fn milestone(value: &Map<String, Value>) -> bool {
    value
        .get("number")
        .and_then(Value::as_u64)
        .is_some_and(|n| n > 0 && n <= u64::from(u32::MAX))
        && value.get("title").is_some_and(Value::is_string)
        && nullable_string(value.get("description"))
        && nullable_string(value.get("dueOn"))
}

fn candidates(result: &Map<String, Value>, check: impl Fn(&Value) -> bool) -> bool {
    only(result, &["candidates", "truncated"])
        && result
            .get("candidates")
            .and_then(Value::as_array)
            .is_some_and(|items| items.iter().all(check))
        && result.get("truncated").is_some_and(boolean)
}

pub(crate) fn is_write_result(method: &str, result: &Value) -> bool {
    let Some(r) = result.as_object() else {
        return false;
    };
    let field = |key: &str| r.get(key).unwrap_or(&Value::Null);
    match method {
        "issue.capabilities" => {
            let flags = ["create", "comment", "update", "close", "reopen", "metadata"];
            only(r, &[&["accountId"][..], &flags[..]].concat())
                && nonempty(field("accountId"), 512)
                && flags.iter().all(|key| boolean(field(key)))
        }
        "issue.candidates" => {
            only(r, &["labels", "assignees", "truncated"])
                && [field("labels"), field("assignees")].iter().all(|v| {
                    v.as_array().is_some_and(|items| {
                        items.len() <= 30 && items.iter().all(|i| nonempty(i, 256))
                    })
                })
                && boolean(field("truncated"))
        }
        "issue.create" => {
            only(r, &["number", "url"]) && positive(field("number")) && nonempty(field("url"), 2048)
        }
        "pr.routing_identity" => {
            only(r, &["accountId", "viewer"])
                && nonempty(field("accountId"), usize::MAX)
                && nonempty(field("viewer"), usize::MAX)
        }
        "pr.merge_hold" => {
            only(r, &["reason"])
                && r.get("reason").is_some_and(|reason| {
                    reason.is_null() || one_of(reason, &["draft", "label", "description"])
                })
        }
        "pr.capabilities" => {
            only(
                r,
                &[
                    "capabilities",
                    "viewerPermissions",
                    "accountId",
                    "autoMergeEnabled",
                    "autoMergeMethod",
                    "workflowApprovalsRequired",
                ],
            ) && capabilities(field("capabilities"))
                && permissions(field("viewerPermissions"))
                && optional(r, "accountId", |v| nonempty(v, 512))
                && optional(r, "autoMergeEnabled", boolean)
                && optional(r, "autoMergeMethod", |v| {
                    one_of(v, &["merge", "squash", "rebase", "fast-forward"])
                })
                && optional(r, "workflowApprovalsRequired", |v| {
                    v.as_u64().is_some_and(|n| n <= u64::from(u32::MAX))
                })
        }
        "pr.base_candidates" => {
            only(r, &["candidates", "truncated"])
                && field("candidates").as_array().is_some_and(|items| {
                    items.len() <= 100
                        && items.iter().all(|v| {
                            nonempty(v, 255)
                                && v.as_str().is_some_and(|s| {
                                    !s.chars().any(|c| c <= '\u{20}' || c == '\u{7f}')
                                })
                        })
                })
                && boolean(field("truncated"))
        }
        "pr.reviewer_candidates" => candidates(r, reviewer),
        "pr.label_candidates" => candidates(r, label),
        "pr.assignee_candidates" => candidates(r, assignee),
        "pr.milestone_candidates" => candidates(r, |v| {
            v.as_object().is_some_and(|m| {
                only(m, &["number", "title", "description", "dueOn", "isCurrent"])
                    && m.get("isCurrent").is_some_and(boolean)
                    && milestone(m)
            })
        }),
        "pr.watch_fingerprints" => {
            only(r, &["fingerprints"])
                && field("fingerprints").as_array().is_some_and(|items| {
                    (1..=10).contains(&items.len())
                        && items.iter().all(|value| {
                            value.is_null()
                                || value.as_object().is_some_and(|f| {
                                    only(f, &["status", "remarks", "updated"])
                                        && ["status", "remarks", "updated"].iter().all(|key| {
                                            f.get(*key).and_then(Value::as_str).is_some_and(|s| {
                                                s.len() == 64
                                                    && s.bytes().all(|b| {
                                                        b.is_ascii_digit()
                                                            || (b'a'..=b'f').contains(&b)
                                                    })
                                            })
                                        })
                                })
                        })
                })
        }
        // The summary's own shape is checked against the request by the caller.
        "pr.run_action" => only(r, &["summary"]) && optional(r, "summary", Value::is_object),
        _ => r.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::is_write_result;

    #[test]
    fn plain_writes_answer_an_empty_object_only() {
        assert!(is_write_result("pr.comment", &json!({})));
        assert!(!is_write_result("pr.comment", &json!({"ok": true})));
        assert!(!is_write_result("pr.comment", &json!([])));
    }

    #[test]
    fn candidate_lists_are_closed_shapes() {
        let reviewer = json!({"id": "u1", "kind": "user", "isRequested": false, "login": "ann",
            "name": null, "avatarUrl": null});
        assert!(is_write_result(
            "pr.reviewer_candidates",
            &json!({"candidates": [reviewer], "truncated": false})
        ));
        let mut extra = reviewer.clone();
        extra["email"] = json!("x");
        assert!(!is_write_result(
            "pr.reviewer_candidates",
            &json!({"candidates": [extra], "truncated": false})
        ));
        let label = json!({"name": "bug", "color": null, "description": null, "isApplied": true});
        assert!(is_write_result(
            "pr.label_candidates",
            &json!({"candidates": [label], "truncated": true})
        ));
        assert!(!is_write_result(
            "pr.label_candidates",
            &json!({"candidates": [{"name": " bug", "color": null, "description": null, "isApplied": true}], "truncated": true})
        ));
    }

    #[test]
    fn capabilities_and_hold_answers_are_checked() {
        let capabilities = json!({"diff": true, "comment": true, "actions": ["merge"],
            "mergeMethods": ["merge"], "search": false,
            "review": {"inlineComment": true, "reply": true, "resolve": false, "verdicts": []},
            "reviewers": {"request": true, "listCandidates": true}});
        let viewer = json!({"actions": [], "comment": true, "resolve": false, "verdicts": [],
            "requestReviewers": false, "labels": false, "editChangeRequest": true, "maintainerEdits": false});
        assert!(is_write_result(
            "pr.capabilities",
            &json!({"capabilities": capabilities, "viewerPermissions": viewer, "accountId": "7"})
        ));
        assert!(!is_write_result(
            "pr.capabilities",
            &json!({"capabilities": capabilities, "viewerPermissions": viewer, "accountId": ""})
        ));
        assert!(is_write_result("pr.merge_hold", &json!({"reason": null})));
        assert!(is_write_result(
            "pr.merge_hold",
            &json!({"reason": "label"})
        ));
        assert!(!is_write_result(
            "pr.merge_hold",
            &json!({"reason": "other"})
        ));
        assert!(is_write_result("pr.run_action", &json!({})));
        assert!(!is_write_result("pr.run_action", &json!({"summary": 1})));
        assert!(is_write_result(
            "pr.routing_identity",
            &json!({"accountId": "1", "viewer": "me"})
        ));
    }
}
