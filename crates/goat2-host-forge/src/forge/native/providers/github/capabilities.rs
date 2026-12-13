//! `pr.capabilities` and `pr.merge_hold`, matching the GitHub helper.
use super::transport::{Admission, Ctx, GhError, Graphql, fixed_failure};
use super::{api, core, identity, mapping, people};
use crate::forge::ForgeError;
use serde_json::{Value, json};
use std::time::Duration;

#[path = "capabilities_markdown.rs"]
mod markdown;
#[cfg(test)]
#[path = "capabilities_tests.rs"]
mod tests;

const VIEWER: &str = "query ViewerPermissions($owner:String!$name:String!$number:Int!){goatRateLimit:rateLimit{cost} repository(owner:$owner name:$name){mergeCommitAllowed squashMergeAllowed rebaseMergeAllowed autoMergeAllowed viewerPermission pullRequest(number:$number){viewerCanUpdate viewerDidAuthor headRepository{viewerPermission}}}}";

async fn viewer(cx: &Ctx, key: &mapping::Key<'_>) -> Result<Value, ForgeError> {
    let (owner, name) = api::split_repository(key.repository).ok_or(ForgeError::Transport)?;
    let mut query = Graphql::new(
        "getViewerAccess",
        VIEWER,
        "ViewerPermissions",
        json!({"owner":owner,"name":name,"number":key.number}),
    );
    query.allow_reserve = true;
    let data = cx.graphql(query).await.map_err(|e| fixed_failure(&e))?;
    let repo = data.get("repository").ok_or(ForgeError::Transport)?;
    if repo.is_null() {
        return Err(ForgeError::NotFound);
    }
    for field in [
        "mergeCommitAllowed",
        "squashMergeAllowed",
        "rebaseMergeAllowed",
        "autoMergeAllowed",
    ] {
        if !repo[field].is_boolean() {
            return Err(ForgeError::Transport);
        }
    }
    let valid_permission = |value: Option<&Value>| {
        value.is_some_and(|v| {
            v.is_null()
                || matches!(
                    v.as_str(),
                    Some("READ" | "TRIAGE" | "WRITE" | "MAINTAIN" | "ADMIN")
                )
        })
    };
    if !valid_permission(repo.get("viewerPermission")) {
        return Err(ForgeError::Transport);
    }
    let pr = repo.get("pullRequest").ok_or(ForgeError::Transport)?;
    if !pr.is_null() {
        if !pr["viewerCanUpdate"].is_boolean() || !pr["viewerDidAuthor"].is_boolean() {
            return Err(ForgeError::Transport);
        }
        let head = pr.get("headRepository").ok_or(ForgeError::Transport)?;
        if !head.is_null() && !valid_permission(head.get("viewerPermission")) {
            return Err(ForgeError::Transport);
        }
    }
    let permission = repo["viewerPermission"].as_str().unwrap_or("");
    let can_write = matches!(permission, "WRITE" | "MAINTAIN" | "ADMIN");
    let triage = can_write || permission == "TRIAGE";
    let update = pr["viewerCanUpdate"] != false;
    let author = pr["viewerDidAuthor"] == true;
    let head_write = matches!(
        pr["headRepository"]["viewerPermission"].as_str(),
        Some("WRITE" | "MAINTAIN" | "ADMIN")
    );
    let mut actions = Vec::new();
    if head_write {
        actions.push("delete-branch");
    }
    if can_write {
        actions.push("merge");
        if repo["autoMergeAllowed"] == true {
            actions.push("enable-auto-merge");
        }
        actions.extend(["disable-auto-merge", "revert", "approve-workflows"]);
    }
    if update {
        actions.extend(["ready", "draft", "close", "reopen"]);
    }
    let mut result = json!({"actions":actions,"comment":true,"resolve":can_write || author,"verdicts":if author { vec!["comment"] } else { vec!["comment","approve","request-changes"] },"requestReviewers":can_write,"labels":triage});
    if can_write {
        result["stackRebase"] = json!(true);
    }
    Ok(result)
}

async fn initial_viewer(cx: &Ctx, key: &mapping::Key<'_>) -> Result<Value, ForgeError> {
    match core::change_request(cx, key.host, key.repository, key.number).await {
        Ok(detail) => {
            let mut v = detail.viewer_permissions;
            v.as_object_mut().map(|o| o.remove("maintainerEdits"));
            Ok(v)
        }
        Err(e @ GhError::RateLimited { .. }) | Err(e @ GhError::Fence(_)) => Err(fixed_failure(&e)),
        Err(_) => viewer(cx, key).await,
    }
}

fn optional(
    result: Result<Result<bool, ForgeError>, tokio::time::error::Elapsed>,
) -> Result<bool, ForgeError> {
    match result {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(e @ (ForgeError::Cancelled | ForgeError::BadRequest))) => Err(e),
        _ => Ok(false),
    }
}

pub(crate) async fn rpc_capabilities(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let key = mapping::key(params)?;
    // The nested Promise.all starts these three reads together; replay their recorded order.
    let mut tickets = cx
        .admit_together(&[
            Admission {
                allow_reserve: true,
                ..Admission::graphql("assigneeCandidates")
            },
            Admission {
                allow_reserve: true,
                ..Admission::graphql("assigneeCandidates")
            },
            Admission {
                allow_reserve: true,
                ..Admission::graphql("getPullRequestDetail")
            },
        ])
        .into_iter();
    let (Some(milestone), Some(assignee), Some(baseline)) =
        (tickets.next(), tickets.next(), tickets.next())
    else {
        return Err(ForgeError::Transport);
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let milestone = optional(
        tokio::time::timeout_at(
            deadline,
            people::read_milestone_permission(&cx.with_ticket(milestone), params),
        )
        .await,
    )?;
    let assignee = optional(
        tokio::time::timeout_at(
            deadline,
            people::read_assignee_permission(&cx.with_ticket(assignee), params),
        )
        .await,
    )?;
    // v1 getViewerPermissions({includeUpdateBranch: true}) reads the detail under
    // Interactive=true: every request of that read, follow-up pages included, may use the reserve.
    let mut permissions = initial_viewer(&cx.interactive().with_ticket(baseline), &key).await?;
    let detail = core::change_request(cx, key.host, key.repository, key.number)
        .await
        .map_err(|e| fixed_failure(&e))?;
    api::verify_pr_url(key.host, key.repository, key.number, &detail.url)?;
    let identity = identity::routing_identity(cx, false)
        .await
        .map_err(|e| fixed_failure(&e))?;
    let actions = permissions["actions"]
        .as_array()
        .ok_or(ForgeError::Transport)?;
    let mut actions: Vec<String> = actions
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    permissions["editChangeRequest"] = json!(actions.iter().any(|a| a == "ready"));
    permissions["maintainerEdits"] = json!(detail.viewer_permissions["maintainerEdits"] == true);
    permissions["labels"] = json!(permissions["labels"] == true);
    permissions["assignees"] = json!(assignee);
    permissions["milestone"] = json!(milestone);
    if actions.iter().any(|a| a == "approve-workflows") {
        actions.extend(
            [
                "rerun-failed-checks",
                "cancel-workflow-run",
                "dismiss-review",
                "rerun-all-checks",
                "enqueue-merge-queue",
                "dequeue-merge-queue",
                "approve-deployment",
                "reject-deployment",
            ]
            .map(str::to_owned),
        );
        if detail
            .head_repository_name_with_owner
            .as_deref()
            .is_some_and(|v| v.eq_ignore_ascii_case(key.repository))
        {
            actions.push("dispatch-workflow".into());
        }
    }
    if !detail.labels_complete || hold_reason(&detail).is_some() {
        actions.retain(|a| a != "enqueue-merge-queue");
    }
    permissions["actions"] = json!(actions);
    let mut result = json!({"capabilities":{
        "diff":true,"withheldFileDiff":true,"comment":true,
        "actions":["merge","ready","draft","close","reopen","delete-branch","update-branch","enable-auto-merge","disable-auto-merge","revert","approve-workflows","rerun-failed-checks","cancel-workflow-run","dismiss-review","rerun-all-checks","enqueue-merge-queue","dequeue-merge-queue","dispatch-workflow","approve-deployment","reject-deployment"],
        "mergeMethods":["merge","squash","rebase"],"expectedHeadMergeMethods":["merge","squash","rebase"],"deleteBranch":true,"updateMethods":["merge","rebase"],"search":true,"reactions":true,"mentions":true,"referenceSigils":["#"],"viewedFiles":"host",
        "review":{"inlineComment":true,"rangeComment":true,"reply":true,"resolve":true,"verdicts":["comment","approve","request-changes"]},
        "reviewers":{"request":true,"listCandidates":true,"searchCandidates":true},"edit":{"changeRequest":true,"comment":true,"maintainerEdits":true},"stacks":true,"stackActions":true,"labels":true,"checksAlwaysReport":true,"assignees":true,"milestone":true,"deleteComment":true,"workflowRuns":true},
        "viewerPermissions":permissions,"accountId":identity.account_id,"autoMergeEnabled":detail.auto_merge_enabled});
    if let Some(method) = detail.auto_merge_method {
        result["autoMergeMethod"] = json!(method);
    }
    if let Some(count) = detail.workflow_approvals_required {
        result["workflowApprovalsRequired"] = json!(count);
    }
    Ok(result)
}

fn hold_reason(detail: &core::ChangeRequest) -> Option<&'static str> {
    if detail.is_draft {
        return Some("draft");
    }
    merge_hold(&detail.labels, &detail.body)
}

pub(super) fn merge_hold(labels: &[Value], body: &str) -> Option<&'static str> {
    if labels.iter().any(|l| {
        let name = l["name"].as_str().unwrap_or_default().trim().to_lowercase();
        let mut normalized = String::new();
        for c in name.chars() {
            if c == '\'' || c == '’' {
                continue;
            }
            if c.is_ascii_alphanumeric() {
                normalized.push(c);
            } else if !normalized.ends_with('-') {
                normalized.push('-');
            }
        }
        matches!(
            normalized.trim_matches('-'),
            "hold" | "on-hold" | "do-not-merge" | "dont-merge"
        )
    }) {
        return Some("label");
    }
    if markdown::markdown_text_lines(body).iter().any(|line| {
        line.strip_prefix("HOLD").is_some_and(|tail| {
            tail.chars()
                .next()
                .is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_'))
        })
    }) {
        return Some("description");
    }
    None
}

pub(crate) async fn rpc_merge_hold(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let key = mapping::key(params)?;
    let detail = core::change_request(cx, key.host, key.repository, key.number)
        .await
        .map_err(|e| fixed_failure(&e))?;
    api::verify_pr_url(key.host, key.repository, key.number, &detail.url)?;
    if !detail.labels_complete {
        return Err(ForgeError::Unavailable);
    }
    Ok(json!({"reason":hold_reason(&detail)}))
}
