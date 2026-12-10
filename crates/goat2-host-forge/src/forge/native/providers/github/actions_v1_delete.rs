use super::super::super::{
    api,
    transport::{Ctx, Graphql},
};
use super::docs;
use crate::forge::ForgeError;
use serde_json::{Value, json};

pub(super) async fn run(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let repo = params
        .get("repository")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    let number = params
        .get("number")
        .and_then(Value::as_u64)
        .ok_or(ForgeError::Transport)?;
    let (owner, name) = api::split_repository(repo).ok_or(ForgeError::Transport)?;
    let mut query = Graphql::new(
        "deletePullRequestBranch",
        docs::DELETE_STATE,
        "PullRequestBranchToDelete",
        json!({"owner":owner,"name":name,"number":number}),
    );
    query.allow_reserve = true;
    let result = cx.graphql(query).await.map_err(|_| ForgeError::Transport)?;
    let pr = result
        .pointer("/repository/pullRequest")
        .ok_or(ForgeError::Transport)?;
    if pr.get("state").and_then(Value::as_str) == Some("OPEN") {
        return Err(ForgeError::Transport);
    }
    let branch = pr
        .get("headRefName")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(ForgeError::Transport)?;
    let base = pr
        .get("baseRefName")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    let sha = pr
        .get("headRefOid")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(ForgeError::Transport)?;
    let id = pr
        .pointer("/headRepository/id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(ForgeError::Transport)?;
    if branch == base {
        return Err(ForgeError::Transport);
    }
    let reference = format!("refs/heads/{branch}");
    let mut query = Graphql::new(
        "deletePullRequestBranch",
        docs::DELETE_SOURCE,
        "PullRequestSourceBranch",
        json!({"repositoryId":id,"ref":reference}),
    );
    query.allow_reserve = true;
    let found = cx.graphql(query).await.map_err(|_| ForgeError::Transport)?;
    let node = found
        .get("node")
        .filter(|v| v["__typename"] == "Repository")
        .ok_or(ForgeError::Transport)?;
    let current = node.get("ref").ok_or(ForgeError::Transport)?;
    if current.is_null() {
        return Ok(json!({}));
    }
    let default = node
        .pointer("/defaultBranchRef/name")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    if default == branch || current.pointer("/target/oid").and_then(Value::as_str) != Some(sha) {
        return Err(ForgeError::Transport);
    }
    let result = cx.graphql(Graphql::new("deletePullRequestBranch", docs::DELETE, "DeletePullRequestBranch", json!({"input":{"repositoryId":id,"refUpdates":[{"name":reference,"beforeOid":sha,"afterOid":"0000000000000000000000000000000000000000"}]}}))).await.map_err(|_| ForgeError::Transport)?;
    if !result.get("updateRefs").is_some_and(|x| {
        x.is_null()
            || x.get("clientMutationId")
                .is_some_and(|id| id.is_null() || id.is_string())
    }) {
        return Err(ForgeError::Transport);
    }
    Ok(json!({}))
}
