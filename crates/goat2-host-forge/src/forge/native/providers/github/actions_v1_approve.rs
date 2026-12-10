use super::super::super::{
    api,
    transport::{Ctx, Graphql, Rest},
};
use super::docs;
use crate::forge::{ForgeError, native::http::ForgeMethod};
use serde_json::{Value, json};

#[derive(PartialEq)]
struct Head {
    sha: String,
    branch: String,
    owner: String,
}
async fn read_head(
    cx: &Ctx,
    owner: &str,
    name: &str,
    number: u64,
    host: &str,
) -> Result<Option<Head>, ForgeError> {
    let mut query = Graphql::new(
        "getPullRequestDetail",
        docs::APPROVE_CORE,
        "PullRequestCore",
        json!({"owner":owner,"name":name,"number":number,"headRef":format!("refs/pull/{number}/head"),"required":host.eq_ignore_ascii_case("github.com"),"requestedReviewers":100,"mergeQueue":host.eq_ignore_ascii_case("github.com")}),
    );
    query.tolerate_missing_pull_ref = true;
    let data = cx.graphql(query).await.map_err(|_| ForgeError::Transport)?;
    let pr = data
        .pointer("/repository/pullRequest")
        .filter(|v| v.is_object())
        .ok_or(ForgeError::Transport)?;
    for field in [
        "title",
        "url",
        "body",
        "state",
        "mergeable",
        "mergeStateStatus",
        "createdAt",
        "updatedAt",
        "headRefName",
        "baseRefName",
        "headRefOid",
    ] {
        if pr.get(field).and_then(Value::as_str).is_none() {
            return Err(ForgeError::Transport);
        }
    }
    for field in ["number", "additions", "deletions", "changedFiles"] {
        if pr.get(field).and_then(Value::as_u64).is_none() {
            return Err(ForgeError::Transport);
        }
    }
    for field in [
        "isDraft",
        "maintainerCanModify",
        "viewerCanUpdate",
        "viewerDidAuthor",
        "viewerCanUpdateBranch",
    ] {
        if pr.get(field).and_then(Value::as_bool).is_none() {
            return Err(ForgeError::Transport);
        }
    }
    for field in [
        "mergedAt",
        "closedAt",
        "headRepositoryOwner",
        "headRepository",
        "headRef",
        "author",
        "autoMergeRequest",
        "baseRef",
        "reviewRequests",
        "labels",
        "commits",
        "reviewDecision",
    ] {
        if pr.get(field).is_none() {
            return Err(ForgeError::Transport);
        }
    }
    if pr.pointer("/commits/nodes").is_none()
        || pr
            .pointer("/labels/pageInfo/hasNextPage")
            .and_then(Value::as_bool)
            .is_none()
    {
        return Err(ForgeError::Transport);
    }
    let cross = pr
        .get("isCrossRepository")
        .and_then(Value::as_bool)
        .ok_or(ForgeError::Transport)?;
    if !cross {
        return Ok(None);
    }
    let text = |v: Option<&Value>| {
        v.and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .ok_or(ForgeError::Transport)
    };
    Ok(Some(Head {
        sha: text(pr.get("headRefOid"))?,
        branch: text(pr.get("headRefName"))?,
        owner: text(pr.pointer("/headRepositoryOwner/login"))?,
    }))
}
async fn runs(
    cx: &Ctx,
    owner: &str,
    name: &str,
    number: u64,
    head: &Head,
) -> Result<Vec<u64>, ForgeError> {
    let mut matching = Vec::new();
    let mut cursor: Option<String> = None;
    let mut count = 0usize;
    for page in 0..10 {
        let mut vars = json!({"owner":owner,"name":name,"head":head.branch});
        if let Some(after) = &cursor {
            vars["after"] = json!(after);
        }
        let mut query = Graphql::new(
            "listWorkflowRunsRequiringApproval",
            docs::APPROVE_HEADS,
            "PullRequestHeads",
            vars,
        );
        query.allow_reserve = true;
        let data = cx.graphql(query).await.map_err(|_| ForgeError::Transport)?;
        let conn = data
            .pointer("/repository/pullRequests")
            .ok_or(ForgeError::Transport)?;
        let nodes = conn
            .get("nodes")
            .and_then(Value::as_array)
            .ok_or(ForgeError::Transport)?;
        count += nodes.len();
        if count > 1000 {
            return Err(ForgeError::Transport);
        }
        for p in nodes {
            if p.get("headRefOid").and_then(Value::as_str) == Some(&head.sha)
                && p.get("isCrossRepository").and_then(Value::as_bool) == Some(true)
                && p.pointer("/headRepositoryOwner/login")
                    .and_then(Value::as_str)
                    .is_some_and(|o| o.eq_ignore_ascii_case(&head.owner))
            {
                matching.push(
                    p.get("number")
                        .and_then(Value::as_u64)
                        .ok_or(ForgeError::Transport)?,
                );
            }
        }
        if !conn
            .pointer("/pageInfo/hasNextPage")
            .and_then(Value::as_bool)
            .ok_or(ForgeError::Transport)?
        {
            break;
        }
        if page == 9 {
            return Err(ForgeError::Transport);
        }
        cursor = Some(
            conn.pointer("/pageInfo/endCursor")
                .and_then(Value::as_str)
                .ok_or(ForgeError::Transport)?
                .to_owned(),
        );
    }
    let route = format!("repos/{owner}/{name}");
    let mut out = Vec::new();
    for page in 1..=11 {
        let path = format!(
            "{route}/actions/runs?head_sha={}&branch={}&event=pull_request&status=action_required&per_page=100&page={page}",
            api::encode_component(&head.sha),
            api::encode_component(&head.branch)
        );
        let response = cx
            .rest(Rest::get("listWorkflowRunsRequiringApproval", path))
            .await
            .map_err(|_| ForgeError::Transport)?;
        let body = response.json().ok_or(ForgeError::Transport)?;
        let items = body
            .get("workflow_runs")
            .and_then(Value::as_array)
            .ok_or(ForgeError::Transport)?;
        for run in items {
            out.push(
                run.get("id")
                    .and_then(Value::as_u64)
                    .ok_or(ForgeError::Transport)?,
            );
        }
        if out.len() > 1000 {
            return Err(ForgeError::Transport);
        }
        if items.len() < 100 {
            break;
        }
    }
    if matching != [number] {
        return Err(ForgeError::Transport);
    }
    Ok(out)
}
pub(super) async fn run(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let repository = params
        .get("repository")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    let host = params
        .get("host")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    let number = params
        .get("number")
        .and_then(Value::as_u64)
        .ok_or(ForgeError::Transport)?;
    let (owner, name) = api::split_repository(repository).ok_or(ForgeError::Transport)?;
    let Some(head) = read_head(cx, owner, name, number, host).await? else {
        return Ok(json!({}));
    };
    let found = runs(cx, owner, name, number, &head).await?;
    for id in found {
        let current = read_head(cx, owner, name, number, host)
            .await?
            .ok_or(ForgeError::Transport)?;
        if current.sha != head.sha
            || current.branch != head.branch
            || !current.owner.eq_ignore_ascii_case(&head.owner)
        {
            return Err(ForgeError::Transport);
        }
        if runs(cx, owner, name, number, &current).await?.contains(&id) {
            cx.rest(Rest::new(
                "approveWorkflowRun",
                ForgeMethod::Post,
                format!("repos/{owner}/{name}/actions/runs/{id}/approve"),
            ))
            .await
            .map_err(|_| ForgeError::Transport)?;
        }
    }
    Ok(json!({}))
}
