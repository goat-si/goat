//! `pr.update`, `pr.comment`, `pr.update_comment`, `pr.submit_review`, `pr.reply_thread`, `pr.set_thread_resolution`, `pr.set_reaction`, `pr.set_file_viewed`.
//!
//! Adapts the helper's review writes and v1 GitHub pull-request API.

use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::Mutex;

use super::api::repo_route;
use super::transport::{Ctx, Graphql, Rest};
use crate::forge::ForgeError;

#[path = "review_writes_extra.rs"]
mod extra;
use crate::forge::native::http::ForgeMethod;

pub(crate) async fn rpc_update(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    validate_key(
        params,
        &["title", "body", "maintainerCanModify", "baseRefName"],
    )?;
    let Some(base) = params.get("baseRefName").and_then(Value::as_str) else {
        if params.get("baseRefName").is_some() {
            return Err(ForgeError::Transport);
        }
        return update_details(cx, params).await;
    };
    let valid = !base.is_empty()
        && base.trim() == base
        && base.encode_utf16().count() <= 255
        && !base.chars().any(|c| c <= '\u{20}' || c == '\u{7f}');
    let fields = ["title", "body", "maintainerCanModify"];
    if !valid || fields.iter().any(|field| params.get(field).is_some()) {
        return Err(ForgeError::Transport);
    }
    let repository = params
        .get("repository")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    let number = params
        .get("number")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0)
        .ok_or(ForgeError::Transport)?;
    change_base(cx, repository, number, base).await?;
    Ok(json!({}))
}

/// Both the panel and a stack retarget send this single base-only write.
/// The stack caller also checks the returned head and base revisions.
pub(super) async fn change_base(
    cx: &Ctx,
    repository: &str,
    number: u64,
    base: &str,
) -> Result<Value, ForgeError> {
    let route = repo_route(repository).ok_or(ForgeError::WritePrecondition)?;
    let result = cx
        .rest(
            Rest::new(
                "changePullRequestBase",
                ForgeMethod::Patch,
                format!("{route}/pulls/{number}"),
            )
            .body(json!({"base": base})),
        )
        .await
        .map_err(|_| ForgeError::Transport)?;
    let value = result.json().ok_or(ForgeError::Transport)?;
    if value.get("number").and_then(Value::as_u64) != Some(number)
        || value.pointer("/base/ref").and_then(Value::as_str) != Some(base)
    {
        return Err(ForgeError::Transport);
    }
    Ok(value)
}

pub(crate) async fn rpc_comment(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    validate_key(params, &["body"])?;
    let body = params
        .get("body")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.encode_utf16().count() <= 65_536)
        .ok_or(ForgeError::Transport)?;
    let id = node_id(cx, params, "commentOnPullRequest").await?;
    let result = cx.graphql(Graphql::new("commentOnPullRequest", "mutation AddComment($subjectId:ID!$body:String!){addComment(input:{subjectId:$subjectId body:$body}){clientMutationId}}", "AddComment", json!({"subjectId":id,"body":body}))).await.map_err(|_| ForgeError::Transport)?;
    if !result.get("addComment").is_some_and(|v| {
        v.is_null()
            || v.get("clientMutationId")
                .is_some_and(|x| x.is_null() || x.is_string())
    }) {
        return Err(ForgeError::Transport);
    }
    Ok(json!({}))
}

async fn node_id(cx: &Ctx, params: &Value, operation: &'static str) -> Result<String, ForgeError> {
    let repo = params
        .get("repository")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    let (owner, name) = selector(repo);
    let number = params
        .get("number")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0)
        .ok_or(ForgeError::Transport)?;
    let key = format!("{} {owner}/{name} {number}", cx.host);
    let cache = cx.shared.extension::<NodeIds>();
    {
        let mut entries = cache.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(index) = entries.iter().position(|(k, _)| k == &key)
            && let Some(entry) = entries.remove(index)
        {
            let id = entry.1.clone();
            entries.push_back(entry);
            return Ok(id);
        }
    }
    let mut query = Graphql::new(
        operation,
        "query PullRequestNodeId($owner:String!$name:String!$number:Int!){goatRateLimit:rateLimit{cost} repository(owner:$owner name:$name){pullRequest(number:$number){id}}}",
        "PullRequestNodeId",
        json!({"owner":owner,"name":name,"number":number}),
    );
    query.allow_reserve = true;
    let result = cx.graphql(query).await.map_err(|_| ForgeError::Transport)?;
    let id = result
        .pointer("/repository/pullRequest/id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or(ForgeError::Transport)?;
    let mut entries = cache.0.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(index) = entries.iter().position(|(k, _)| k == &key) {
        entries.remove(index);
    }
    if entries.len() >= 128 {
        entries.pop_front();
    }
    entries.push_back((key, id.clone()));
    Ok(id)
}

#[derive(Default)]
struct NodeIds(Mutex<VecDeque<(String, String)>>);

fn selector(repository: &str) -> (&str, &str) {
    let mut parts = repository
        .trim()
        .split('/')
        .filter(|part| !part.is_empty())
        .rev();
    let name = parts.next().unwrap_or_default();
    let owner = parts.next().unwrap_or_default();
    (owner, name)
}

async fn update_details(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let fields = ["title", "body", "maintainerCanModify"];
    if fields.iter().all(|k| params.get(k).is_none()) {
        return Err(ForgeError::Transport);
    }
    if params.get("title").is_some_and(|v| {
        nonempty_string(v).is_err() || v.as_str().is_some_and(|s| s.encode_utf16().count() > 1024)
    }) || params
        .get("body")
        .is_some_and(|v| v.as_str().is_none_or(|s| s.encode_utf16().count() > 65_536))
        || params
            .get("maintainerCanModify")
            .is_some_and(|v| !v.is_boolean())
    {
        return Err(ForgeError::Transport);
    }
    let id = node_id(cx, params, "updatePullRequest").await?;
    let mut variables = json!({"pullRequestId": id});
    for field in fields {
        if let Some(value) = params.get(field) {
            variables[field] = value.clone();
        }
    }
    let result = cx.graphql(Graphql::new("updatePullRequest", "mutation UpdatePullRequest($pullRequestId:ID!$title:String$body:String$maintainerCanModify:Boolean){updatePullRequest(input:{pullRequestId:$pullRequestId title:$title body:$body maintainerCanModify:$maintainerCanModify}){pullRequest{id}}}", "UpdatePullRequest", variables)).await.map_err(|_| ForgeError::Transport)?;
    if !result.get("updatePullRequest").is_some_and(|v| {
        v.is_null()
            || v.get("pullRequest")
                .is_some_and(|p| p.is_null() || p.get("id").is_some_and(Value::is_string))
    }) {
        return Err(ForgeError::Transport);
    }
    Ok(json!({}))
}

pub(crate) async fn rpc_update_comment(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    validate_key(params, &["commentId", "kind", "body"])?;
    let id = nonempty_string(params.get("commentId").ok_or(ForgeError::Transport)?)?;
    if matches!(
        params.get("kind").and_then(Value::as_str),
        Some("delete-issue-comment" | "delete-review-comment")
    ) {
        return extra::delete_comment(cx, params, id).await;
    }
    let body = params
        .get("body")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.encode_utf16().count() <= 65_536)
        .ok_or(ForgeError::Transport)?;
    let (name, doc, field, nested) = match params.get("kind").and_then(Value::as_str) {
        Some("issue-comment") => (
            "UpdateIssueComment",
            "mutation UpdateIssueComment($commentId:ID!$body:String!){updateIssueComment(input:{id:$commentId body:$body}){issueComment{id}}}",
            "updateIssueComment",
            "issueComment",
        ),
        Some("review-comment") => (
            "UpdateReviewComment",
            "mutation UpdateReviewComment($commentId:ID!$body:String!){updatePullRequestReviewComment(input:{pullRequestReviewCommentId:$commentId body:$body}){pullRequestReviewComment{id}}}",
            "updatePullRequestReviewComment",
            "pullRequestReviewComment",
        ),
        _ => return Err(ForgeError::Transport),
    };
    if !subject_belongs(cx, params, id, "updateComment").await? {
        return Err(ForgeError::Transport);
    }
    let result = cx
        .graphql(Graphql::new(
            "updateComment",
            doc,
            name,
            json!({"commentId":id,"body":body}),
        ))
        .await
        .map_err(|_| ForgeError::Transport)?;
    if !valid_object_id(&result, field, nested) {
        return Err(ForgeError::Transport);
    }
    Ok(json!({}))
}

pub(crate) async fn rpc_submit_review(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    validate_key(
        params,
        &["expectedHeadSha", "verdict", "body", "comments", "revision"],
    )?;
    let event = match params.get("verdict").and_then(Value::as_str) {
        Some("approve") => "APPROVE",
        Some("comment") => "COMMENT",
        Some("request-changes") => "REQUEST_CHANGES",
        _ => return Err(ForgeError::Transport),
    };
    let body = params
        .get("body")
        .and_then(Value::as_str)
        .filter(|v| v.encode_utf16().count() <= 65_536)
        .ok_or(ForgeError::Transport)?;
    let mut comments = Vec::new();
    for draft in params
        .get("comments")
        .and_then(Value::as_array)
        .ok_or(ForgeError::Transport)?
    {
        let obj = draft.as_object().ok_or(ForgeError::Transport)?;
        if obj.keys().any(|k| {
            !["path", "oldPath", "position", "startPosition", "body"].contains(&k.as_str())
        }) {
            return Err(ForgeError::Transport);
        }
        let path = obj
            .get("path")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.trim() == *s)
            .ok_or(ForgeError::Transport)?;
        if obj
            .get("oldPath")
            .is_some_and(|v| v.as_str().is_none_or(|s| s.is_empty() || s.trim() != s))
        {
            return Err(ForgeError::Transport);
        }
        let text = obj
            .get("body")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.encode_utf16().count() <= 65_536)
            .ok_or(ForgeError::Transport)?;
        let end = review_position(obj.get("position").ok_or(ForgeError::Transport)?)?;
        let start = obj.get("startPosition").map(review_position).transpose()?;
        let mut item = json!({"path":path,"line":end.0,"side":end.1,"body":text});
        if let Some(start) = start.filter(|start| *start != end) {
            item["start_line"] = json!(start.0);
            item["start_side"] = json!(start.1);
        }
        comments.push(item);
    }
    let repo = params
        .get("repository")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    let (owner, name) = selector(repo);
    let number = params
        .get("number")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0)
        .ok_or(ForgeError::Transport)?;
    let route = format!("repos/{owner}/{name}/pulls/{number}");
    let expected = params
        .get("expectedHeadSha")
        .map(nonempty_string)
        .transpose()?;
    let revision = params.get("revision");
    let mut revision_head = None;
    if let Some(rev) = revision {
        let rev = rev.as_object().ok_or(ForgeError::Transport)?;
        if rev.keys().any(|k| k != "headSha" && k != "baseSha") {
            return Err(ForgeError::Transport);
        }
        let head = nonempty_string(rev.get("headSha").ok_or(ForgeError::Transport)?)?;
        let base = rev.get("baseSha").map(nonempty_string).transpose()?;
        let result = cx
            .rest(Rest::get("submitReview", &route))
            .await
            .map_err(|_| ForgeError::Transport)?;
        let current = result.json().ok_or(ForgeError::Transport)?;
        if current.pointer("/head/sha").and_then(Value::as_str) != Some(head)
            || base.is_some_and(|s| current.pointer("/base/sha").and_then(Value::as_str) != Some(s))
        {
            return Err(ForgeError::Transport);
        }
        revision_head = Some(head);
    }
    let mut payload = json!({"event": event, "body": body, "comments": comments});
    if let Some(head) = expected.or(revision_head) {
        payload["commit_id"] = json!(head);
    }
    cx.rest(
        Rest::new(
            "submitReview",
            ForgeMethod::Post,
            format!("{route}/reviews"),
        )
        .body(payload),
    )
    .await
    .map_err(|_| ForgeError::Transport)?;
    Ok(json!({}))
}

fn nonempty_string(value: &Value) -> Result<&str, ForgeError> {
    value
        .as_str()
        .filter(|s| !s.is_empty() && s.trim() == *s)
        .ok_or(ForgeError::Transport)
}

fn review_position(value: &Value) -> Result<(u64, &'static str), ForgeError> {
    let obj = value.as_object().ok_or(ForgeError::Transport)?;
    let (key, side, allowed): (&str, &str, &[&str]) = match obj.get("kind").and_then(Value::as_str)
    {
        Some("added") => ("newLine", "RIGHT", &["kind", "newLine"]),
        Some("deleted") => ("oldLine", "LEFT", &["kind", "oldLine"]),
        Some("context") => {
            if obj
                .get("oldLine")
                .and_then(Value::as_u64)
                .filter(|n| *n > 0 && *n <= 9_007_199_254_740_991)
                .is_none()
                || obj
                    .get("newLine")
                    .and_then(Value::as_u64)
                    .filter(|n| *n > 0 && *n <= 9_007_199_254_740_991)
                    .is_none()
            {
                return Err(ForgeError::Transport);
            }
            match obj.get("side").and_then(Value::as_str) {
                Some("left") => ("oldLine", "LEFT", &["kind", "oldLine", "newLine", "side"]),
                Some("right") => ("newLine", "RIGHT", &["kind", "oldLine", "newLine", "side"]),
                _ => return Err(ForgeError::Transport),
            }
        }
        _ => return Err(ForgeError::Transport),
    };
    if obj.keys().any(|k| !allowed.contains(&k.as_str())) {
        return Err(ForgeError::Transport);
    }
    let line = obj
        .get(key)
        .and_then(Value::as_u64)
        .filter(|n| *n > 0 && *n <= 9_007_199_254_740_991)
        .ok_or(ForgeError::Transport)?;
    Ok((line, side))
}

pub(crate) async fn rpc_reply_thread(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    validate_key(params, &["threadId", "body"])?;
    let id = nonempty_string(params.get("threadId").ok_or(ForgeError::Transport)?)?;
    let body = params
        .get("body")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.encode_utf16().count() <= 65_536)
        .ok_or(ForgeError::Transport)?;
    if !subject_belongs(cx, params, id, "replyToReviewThread").await? {
        return Err(ForgeError::Transport);
    }
    let result = cx.graphql(Graphql::new("replyToReviewThread", "mutation AddReviewThreadReply($threadId:ID!$body:String!){addPullRequestReviewThreadReply(input:{pullRequestReviewThreadId:$threadId body:$body}){comment{id}}}", "AddReviewThreadReply", json!({"threadId":id,"body":body}))).await.map_err(|_| ForgeError::Transport)?;
    if !valid_object_id(&result, "addPullRequestReviewThreadReply", "comment") {
        return Err(ForgeError::Transport);
    }
    Ok(json!({}))
}

pub(crate) async fn rpc_set_thread_resolution(
    cx: &Ctx,
    params: &Value,
) -> Result<Value, ForgeError> {
    validate_key(params, &["threadId", "resolved"])?;
    let id = nonempty_string(params.get("threadId").ok_or(ForgeError::Transport)?)?;
    let resolved = params
        .get("resolved")
        .and_then(Value::as_bool)
        .ok_or(ForgeError::Transport)?;
    if !subject_belongs(cx, params, id, "setReviewThreadResolution").await? {
        return Err(ForgeError::Transport);
    }
    let (name, doc, field) = if resolved {
        (
            "ResolveReviewThread",
            "mutation ResolveReviewThread($threadId:ID!){resolveReviewThread(input:{threadId:$threadId}){thread{isResolved}}}",
            "resolveReviewThread",
        )
    } else {
        (
            "UnresolveReviewThread",
            "mutation UnresolveReviewThread($threadId:ID!){unresolveReviewThread(input:{threadId:$threadId}){thread{isResolved}}}",
            "unresolveReviewThread",
        )
    };
    let result = cx
        .graphql(Graphql::new(
            "setReviewThreadResolution",
            doc,
            name,
            json!({"threadId":id}),
        ))
        .await
        .map_err(|_| ForgeError::Transport)?;
    if !result.get(field).is_some_and(|v| {
        v.is_null()
            || v.get("thread")
                .is_some_and(|t| t.is_null() || t.get("isResolved").is_some_and(Value::is_boolean))
    }) {
        return Err(ForgeError::Transport);
    }
    Ok(json!({}))
}

fn valid_object_id(value: &Value, field: &str, nested: &str) -> bool {
    value.get(field).is_some_and(|v| {
        v.is_null()
            || v.get(nested)
                .is_some_and(|n| n.is_null() || n.get("id").is_some_and(Value::is_string))
    })
}

pub(crate) async fn rpc_set_reaction(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    validate_key(params, &["subjectId", "content", "reacted"])?;
    let content = match params.get("content").and_then(Value::as_str) {
        Some("thumbs-up") => "THUMBS_UP",
        Some("thumbs-down") => "THUMBS_DOWN",
        Some("laugh") => "LAUGH",
        Some("hooray") => "HOORAY",
        Some("confused") => "CONFUSED",
        Some("heart") => "HEART",
        Some("rocket") => "ROCKET",
        Some("eyes") => "EYES",
        _ => return Err(ForgeError::Transport),
    };
    let reacted = params
        .get("reacted")
        .and_then(Value::as_bool)
        .ok_or(ForgeError::Transport)?;
    let id = match params.get("subjectId") {
        Some(value) => {
            let id = nonempty_string(value)?;
            if !subject_belongs(cx, params, id, "setReaction").await? {
                return Err(ForgeError::Transport);
            }
            id.to_owned()
        }
        None => node_id(cx, params, "setReaction").await?,
    };
    let (name, doc, field) = if reacted {
        (
            "AddReaction",
            "mutation AddReaction($subjectId:ID!$content:ReactionContent!){addReaction(input:{subjectId:$subjectId content:$content}){reaction{content}}}",
            "addReaction",
        )
    } else {
        (
            "RemoveReaction",
            "mutation RemoveReaction($subjectId:ID!$content:ReactionContent!){removeReaction(input:{subjectId:$subjectId content:$content}){reaction{content}}}",
            "removeReaction",
        )
    };
    let result = cx
        .graphql(Graphql::new(
            "setReaction",
            doc,
            name,
            json!({"subjectId":id,"content":content}),
        ))
        .await
        .map_err(|_| ForgeError::Transport)?;
    if !result.get(field).is_some_and(|v| {
        v.is_null()
            || v.get("reaction")
                .is_some_and(|r| r.is_null() || r.get("content").is_some_and(Value::is_string))
    }) {
        return Err(ForgeError::Transport);
    }
    Ok(json!({}))
}

async fn subject_belongs(
    cx: &Ctx,
    params: &Value,
    subject: &str,
    operation: &'static str,
) -> Result<bool, ForgeError> {
    let repo = params
        .get("repository")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    let (owner, name) = selector(repo);
    let number = params
        .get("number")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0)
        .ok_or(ForgeError::Transport)?;
    let mut query = Graphql::new(
        operation,
        "query PullRequestSubject($owner:String!$name:String!$number:Int!$subjectId:ID!){goatRateLimit:rateLimit{cost} repository(owner:$owner name:$name){pullRequest(number:$number){id}}node(id:$subjectId){__typename id...on IssueComment{pullRequest{id}}...on PullRequestReviewComment{reviewCommentPullRequest:pullRequest{id}}...on PullRequestReview{reviewPullRequest:pullRequest{id}}...on PullRequestReviewThread{threadPullRequest:pullRequest{id}}}}",
        "PullRequestSubject",
        json!({"owner":owner,"name":name,"number":number,"subjectId":subject}),
    );
    query.allow_reserve = operation != "deleteComment";
    let value = cx.graphql(query).await.map_err(|_| ForgeError::Transport)?;
    let expected = value
        .pointer("/repository/pullRequest/id")
        .and_then(Value::as_str);
    let node = value.get("node").ok_or(ForgeError::Transport)?;
    if !node.is_null() && node.get("id").and_then(Value::as_str).is_none() {
        return Err(ForgeError::Transport);
    }
    let actual = match node.get("__typename").and_then(Value::as_str) {
        Some("IssueComment") => node.pointer("/pullRequest/id"),
        Some("PullRequestReviewComment") => node.pointer("/reviewCommentPullRequest/id"),
        Some("PullRequestReview") => node.pointer("/reviewPullRequest/id"),
        Some("PullRequestReviewThread") => node.pointer("/threadPullRequest/id"),
        Some(_) => node.get("id"),
        None if node.is_null() => None,
        None => return Err(ForgeError::Transport),
    }
    .and_then(Value::as_str);
    Ok(expected.is_some() && expected == actual)
}

pub(crate) async fn rpc_set_file_viewed(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    validate_key(params, &["path", "viewed"])?;
    extra::set_file_viewed(cx, params).await
}

fn validate_key(params: &Value, fields: &[&str]) -> Result<(), ForgeError> {
    let obj = params.as_object().ok_or(ForgeError::Transport)?;
    if obj.keys().any(|k| {
        !["cwd", "host", "repository", "number", "pauses"].contains(&k.as_str())
            && !fields.contains(&k.as_str())
    }) || ["cwd", "host", "repository"].iter().any(|k| {
        obj.get(*k)
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
    }) || obj
        .get("number")
        .and_then(Value::as_u64)
        .is_none_or(|n| n == 0 || n > u64::from(u32::MAX))
    {
        return Err(ForgeError::Transport);
    }
    Ok(())
}

#[cfg(test)]
#[path = "review_writes_tests.rs"]
mod tests;
