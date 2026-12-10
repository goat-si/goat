//! Dismiss a scoped review and change a pull request's merge queue membership.

use super::super::{
    detail_extras,
    transport::{Ctx, Graphql, raw_failure},
};
use crate::forge::ForgeError;
use serde_json::{Map, Value, json};

const SUBJECT: &str = "query PullRequestSubject($owner:String!$name:String!$number:Int!$subjectId:ID!){goatRateLimit:rateLimit{cost} repository(owner:$owner name:$name){pullRequest(number:$number){id}}node(id:$subjectId){__typename id...on IssueComment{pullRequest{id}}...on PullRequestReviewComment{reviewCommentPullRequest:pullRequest{id}}...on PullRequestReview{reviewPullRequest:pullRequest{id}}...on PullRequestReviewThread{threadPullRequest:pullRequest{id}}}}";
const SCOPE: &str = "query ReviewDismissScope($owner:String!$name:String!$number:Int!$id:ID!){goatRateLimit:rateLimit{cost} repository(owner:$owner name:$name){pullRequest(number:$number){id}}node(id:$id){__typename ... on PullRequestReview { state pullRequest { id } }}}";
const DISMISS: &str = "mutation DismissReview($id:ID!$message:String!){dismissPullRequestReview(input:{pullRequestReviewId:$id message:$message}){clientMutationId}}";

pub(super) async fn run(
    cx: &Ctx,
    params: &Value,
    input: &Map<String, Value>,
) -> Result<Value, ForgeError> {
    let repo = params
        .get("repository")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    let mut parts = repo.split('/');
    let owner = parts
        .next()
        .filter(|s| !s.is_empty())
        .ok_or(ForgeError::WritePrecondition)?;
    let name = parts
        .next()
        .filter(|s| !s.is_empty())
        .ok_or(ForgeError::WritePrecondition)?;
    if parts.next().is_some() {
        return Err(ForgeError::WritePrecondition);
    }
    let number = params
        .get("number")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0)
        .ok_or(ForgeError::Transport)?;
    match input.get("action").and_then(Value::as_str) {
        Some("dismiss-review") => {
            let id = input
                .get("reviewId")
                .and_then(Value::as_str)
                .ok_or(ForgeError::WritePrecondition)?;
            let message = input
                .get("message")
                .and_then(Value::as_str)
                .ok_or(ForgeError::WritePrecondition)?;
            let subject = cx
                .graphql(Graphql::new(
                    "dismissReview",
                    SUBJECT,
                    "PullRequestSubject",
                    json!({"owner":owner,"name":name,"number":number,"subjectId":id}),
                ))
                .await
                .map_err(|e| raw_failure(&e))?;
            if !subject_belongs(&subject)? {
                return Err(ForgeError::WritePrecondition);
            }
            let scope = cx
                .graphql(Graphql::new(
                    "dismissReview",
                    SCOPE,
                    "ReviewDismissScope",
                    json!({"owner":owner,"name":name,"number":number,"id":id}),
                ))
                .await
                .map_err(|e| raw_failure(&e))?;
            if scope.get("repository").is_none() || scope.get("node").is_none() {
                return Err(ForgeError::Transport);
            }
            let expected = scope
                .pointer("/repository/pullRequest/id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty());
            let node = &scope["node"];
            if expected.is_none()
                || expected != node.pointer("/pullRequest/id").and_then(Value::as_str)
                || node.get("__typename").and_then(Value::as_str) != Some("PullRequestReview")
                || !matches!(
                    node.get("state").and_then(Value::as_str),
                    Some("APPROVED" | "CHANGES_REQUESTED")
                )
            {
                return Err(ForgeError::WritePrecondition);
            }
            let result = cx
                .graphql(Graphql::new(
                    "dismissReview",
                    DISMISS,
                    "DismissReview",
                    json!({"id":id,"message":message}),
                ))
                .await
                .map_err(|e| raw_failure(&e))?;
            let mutation = result
                .get("dismissPullRequestReview")
                .ok_or(ForgeError::Transport)?;
            if mutation.is_null()
                || !mutation
                    .get("clientMutationId")
                    .is_some_and(|v| v.is_null() || v.is_string())
            {
                return Err(ForgeError::Transport);
            }
        }
        Some(action @ ("enqueue-merge-queue" | "dequeue-merge-queue")) => {
            let head = input
                .get("headSha")
                .and_then(Value::as_str)
                .ok_or(ForgeError::WritePrecondition)?;
            let state = detail_extras::merge_queue_state(cx, &cx.host, repo, number)
                .await
                .map_err(|e| raw_failure(&e))?;
            let enqueue = action == "enqueue-merge-queue";
            detail_extras::queue_mutation_for(
                &state,
                if enqueue { "enqueue" } else { "dequeue" },
                head,
            )?;
            let value = if enqueue {
                detail_extras::enqueue(cx, &state.id, head).await
            } else {
                detail_extras::dequeue(cx, &state.id).await
            }
            .map_err(|e| raw_failure(&e))?;
            if !detail_extras::queue_mutation_succeeded(
                &value,
                if enqueue {
                    "enqueuePullRequest"
                } else {
                    "dequeuePullRequest"
                },
            ) {
                return Err(ForgeError::Transport);
            }
        }
        _ => return Err(ForgeError::Transport),
    }
    Ok(json!({}))
}

// Port of isSubjectOfPullRequest; the existing review_writes helper is private to its module.
fn subject_belongs(value: &Value) -> Result<bool, ForgeError> {
    let repository = value.get("repository").ok_or(ForgeError::Transport)?;
    let expected = if repository.is_null() {
        None
    } else {
        nullable_id(repository.get("pullRequest").ok_or(ForgeError::Transport)?)?
    };
    let node = value.get("node").ok_or(ForgeError::Transport)?;
    if node.is_null() {
        return Ok(false);
    }
    let id = node
        .get("id")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    let actual = match node
        .get("__typename")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?
    {
        "IssueComment" => nullable_id(node.get("pullRequest").ok_or(ForgeError::Transport)?)?,
        "PullRequestReviewComment" => Some(
            node.pointer("/reviewCommentPullRequest/id")
                .and_then(Value::as_str)
                .ok_or(ForgeError::Transport)?,
        ),
        "PullRequestReview" => Some(
            node.pointer("/reviewPullRequest/id")
                .and_then(Value::as_str)
                .ok_or(ForgeError::Transport)?,
        ),
        "PullRequestReviewThread" => Some(
            node.pointer("/threadPullRequest/id")
                .and_then(Value::as_str)
                .ok_or(ForgeError::Transport)?,
        ),
        _ => Some(id),
    };
    Ok(expected.is_some() && expected == actual)
}

#[cfg(test)]
#[path = "actions_queue_tests.rs"]
mod tests;

fn nullable_id(value: &Value) -> Result<Option<&str>, ForgeError> {
    if value.is_null() {
        Ok(None)
    } else {
        value
            .get("id")
            .and_then(Value::as_str)
            .map(Some)
            .ok_or(ForgeError::Transport)
    }
}
