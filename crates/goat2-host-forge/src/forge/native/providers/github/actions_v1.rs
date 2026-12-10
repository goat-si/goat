//! GitHub v1 pull request actions.
use super::super::{
    api, mapping,
    transport::{Ctx, Graphql},
};
use crate::forge::ForgeError;
use serde_json::{Map, Value, json};

#[path = "actions_v1_approve.rs"]
mod approve;
#[path = "actions_v1_delete.rs"]
mod delete;
#[path = "actions_v1_docs.rs"]
mod docs;
#[path = "actions_v1_stack.rs"]
mod stack;
#[cfg(test)]
#[path = "actions_v1_tests.rs"]
mod tests;

pub(super) async fn run(
    cx: &Ctx,
    params: &Value,
    input: &Map<String, Value>,
) -> Result<Value, ForgeError> {
    let action = input
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or_default();
    // v1 refuses a pinned auto-merge (GitHubPinnedAutoMergeError, reason pinned-auto-merge) before
    // any request. It is not the helper's WritePreconditionError, so the helper server answers a
    // failed mutating write as result_unknown, which the host sees as Transport (recorded).
    if action == "enable-auto-merge" && input.contains_key("headSha") {
        return Err(ForgeError::Transport);
    }
    if action == "approve-workflows" && !input.contains_key("stackNumber") {
        return approve::run(cx, params).await;
    }
    if action == "delete-branch" && !input.contains_key("stackNumber") {
        return delete::run(cx, params).await;
    }
    if input.contains_key("stackNumber") {
        return stack::run(cx, params, input).await;
    }
    let host = params
        .get("host")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    let repository = params
        .get("repository")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    let number = params
        .get("number")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0)
        .ok_or(ForgeError::Transport)?;
    let (owner, repo) = api::split_repository(repository).ok_or(ForgeError::Transport)?;
    let (name, field, doc, variables) = if matches!(
        action,
        "merge" | "enable-auto-merge" | "update-branch"
    ) {
        let mut query = Graphql::new(
            "runPullRequestAction",
            docs::STATE,
            "PullRequestActionState",
            json!({"owner":owner,"name":repo,"number":number,"headRef":format!("refs/pull/{number}/head")}),
        );
        query.allow_reserve = true;
        query.tolerate_missing_pull_ref = true;
        let found = cx.graphql(query).await.map_err(|_| ForgeError::Transport)?;
        let state = found
            .pointer("/repository/pullRequest")
            .filter(|v| v.is_object())
            .ok_or(ForgeError::Transport)?;
        let id = state
            .get("id")
            .and_then(Value::as_str)
            .ok_or(ForgeError::Transport)?;
        let head = state
            .get("headRefOid")
            .and_then(Value::as_str)
            .ok_or(ForgeError::Transport)?;
        let queue = state
            .get("isMergeQueueEnabled")
            .and_then(Value::as_bool)
            .ok_or(ForgeError::Transport)?;
        if input
            .get("headSha")
            .and_then(Value::as_str)
            .is_some_and(|expected| expected != head || queue)
        {
            // GitHubMergeHeadChangedError / GitHubMergeHeadUnsupportedError (pinned-head-refused):
            // like the pinned auto-merge refusal, the helper answers result_unknown -> Transport.
            return Err(ForgeError::Transport);
        }
        if action == "update-branch" {
            if state
                .pointer("/baseRef/compare/behindBy")
                .and_then(Value::as_u64)
                == Some(0)
            {
                return Ok(json!({}));
            }
            (
                "UpdatePullRequestBranch",
                "updatePullRequestBranch",
                docs::UPDATE,
                json!({"pullRequestId":id,"expectedHeadOid":head,"updateMethod":if input.get("updateMethod").and_then(Value::as_str) == Some("rebase") {"REBASE"} else {"MERGE"}}),
            )
        } else {
            let status = state
                .get("mergeStateStatus")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_ascii_uppercase();
            let auto = queue
                || (action == "enable-auto-merge"
                    && !["CLEAN", "HAS_HOOKS", "UNSTABLE"].contains(&status.as_str()));
            let method = match input.get("mergeMethod").and_then(Value::as_str) {
                Some("squash") => "SQUASH",
                Some("rebase") => "REBASE",
                _ => "MERGE",
            };
            let mut merge = json!({"pullRequestId":id,"mergeMethod":method});
            if let Some(head) = input.get("headSha") {
                merge["expectedHeadOid"] = head.clone();
            }
            if auto {
                (
                    "EnablePullRequestAutoMerge",
                    "enablePullRequestAutoMerge",
                    docs::AUTO,
                    json!({"input":merge}),
                )
            } else {
                (
                    "MergePullRequest",
                    "mergePullRequest",
                    docs::MERGE,
                    json!({"input":merge}),
                )
            }
        }
    } else {
        let (name, field, doc) = match action {
            "revert" => ("RevertPullRequest", "revertPullRequest", docs::REVERT),
            "ready" => (
                "MarkPullRequestReadyForReview",
                "markPullRequestReadyForReview",
                docs::READY,
            ),
            "draft" => (
                "ConvertPullRequestToDraft",
                "convertPullRequestToDraft",
                docs::DRAFT,
            ),
            "close" => ("ClosePullRequest", "closePullRequest", docs::CLOSE),
            "reopen" => ("ReopenPullRequest", "reopenPullRequest", docs::REOPEN),
            "disable-auto-merge" => (
                "DisablePullRequestAutoMerge",
                "disablePullRequestAutoMerge",
                docs::DISABLE,
            ),
            _ => return Err(ForgeError::Unavailable),
        };
        let operation = if action == "revert" {
            "revertPullRequest"
        } else {
            "runPullRequestAction"
        };
        let mut query = Graphql::new(
            operation,
            docs::NODE,
            "PullRequestNodeId",
            json!({"owner":owner,"name":repo,"number":number}),
        );
        query.allow_reserve = true;
        let found = cx.graphql(query).await.map_err(|_| ForgeError::Transport)?;
        let id = found
            .pointer("/repository/pullRequest/id")
            .and_then(Value::as_str)
            .ok_or(ForgeError::Transport)?;
        (name, field, doc, json!({"pullRequestId":id}))
    };
    let result = cx
        .graphql(Graphql::new("runPullRequestAction", doc, name, variables))
        .await
        .map_err(|_| ForgeError::Transport)?;
    if action == "revert" {
        let payload = result
            .get("revertPullRequest")
            .ok_or(ForgeError::Transport)?;
        if !payload.is_null()
            && !payload
                .get("revertPullRequest")
                .is_some_and(|p| p.is_null() || p.get("id").and_then(Value::as_str).is_some())
        {
            return Err(ForgeError::Transport);
        }
        return Ok(json!({}));
    }
    let Some(pr) = result
        .get(field)
        .and_then(|v| v.get("pullRequest"))
        .filter(|v| v.is_object())
    else {
        return Ok(json!({}));
    };
    if [
        "title",
        "url",
        "headRefName",
        "baseRefName",
        "state",
        "updatedAt",
        "headRefOid",
    ]
    .iter()
    .any(|f| pr.get(*f).and_then(Value::as_str).is_none())
        || pr.get("number").and_then(Value::as_u64).is_none()
        || pr.get("isDraft").and_then(Value::as_bool).is_none()
        || ["mergedAt", "closedAt", "author", "autoMergeRequest"]
            .iter()
            .any(|f| pr.get(*f).is_none())
    {
        return Ok(json!({}));
    }
    let state = if pr["state"] == "MERGED"
        || pr["mergedAt"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
    {
        "merged"
    } else if pr["state"] == "CLOSED" {
        "closed"
    } else {
        "open"
    };
    let key = mapping::Key {
        host,
        repository,
        number,
    };
    let url = pr["url"].as_str().ok_or(ForgeError::Transport)?;
    #[cfg(test)]
    let checked_url = url
        .strip_prefix(&cx.urls.origin)
        .map(|p| format!("https://{host}{p}"))
        .unwrap_or_else(|| url.to_owned());
    #[cfg(not(test))]
    let checked_url = url.to_owned();
    api::verify_pr_url(host, repository, number, &checked_url)?;
    let mut value = json!({"number":pr["number"],"title":pr["title"],"url":pr["url"],"state":state,"headBranch":pr["headRefName"],"baseBranch":pr["baseRefName"],"isDraft":pr["isDraft"],"updatedAt":pr["updatedAt"]});
    if let Some(author) = pr["author"].as_object()
        && let Some(login) = author
            .get("login")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        let clean = |key: &str| {
            author
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        };
        let mut actor = json!({"login":login,"name":clean("name"),"avatarUrl":clean("avatarUrl")});
        if author.get("__typename").and_then(Value::as_str) == Some("Bot") {
            actor["isBot"] = json!(true);
        }
        value["author"] = actor;
    }
    Ok(json!({"summary":mapping::to_summary(&key, &value, &cx.now_iso())?}))
}
