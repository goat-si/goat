//! Delete-comment and file-viewed write preconditions.
use super::{Ctx, ForgeError, Graphql, node_id, subject_belongs};
use serde_json::{Value, json};

pub(super) async fn delete_comment(
    cx: &Ctx,
    params: &Value,
    id: &str,
) -> Result<Value, ForgeError> {
    if params.get("body").and_then(Value::as_str) != Some("") {
        return Err(ForgeError::Transport);
    }
    let kind = params
        .get("kind")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    let issue = kind == "delete-issue-comment";
    let repo = params
        .get("repository")
        .and_then(Value::as_str)
        .ok_or(ForgeError::WritePrecondition)?;
    let (owner, name) =
        super::super::api::split_repository(repo).ok_or(ForgeError::WritePrecondition)?;
    let number = params
        .get("number")
        .and_then(Value::as_u64)
        .ok_or(ForgeError::Transport)?;
    if !subject_belongs(cx, params, id, "deleteComment").await? {
        return Err(ForgeError::WritePrecondition);
    }
    let scope = cx.graphql(Graphql::new("deleteComment", "query CommentDeleteScope($owner:String!$name:String!$number:Int!$id:ID!){goatRateLimit:rateLimit{cost} viewer{login}repository(owner:$owner name:$name){pullRequest(number:$number){id}}node(id:$id){__typename ... on IssueComment { author { login } issuePullRequest: pullRequest { id } } ... on PullRequestReviewComment { author { login } reviewPullRequest: pullRequest { id } }}}", "CommentDeleteScope", json!({"owner":owner,"name":name,"number":number,"id":id}))).await.map_err(|_| ForgeError::Transport)?;
    let expected = scope
        .pointer("/repository/pullRequest/id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let node = &scope["node"];
    let actual = node
        .pointer(if issue {
            "/issuePullRequest/id"
        } else {
            "/reviewPullRequest/id"
        })
        .and_then(Value::as_str);
    let viewer = scope
        .pointer("/viewer/login")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let author = node.pointer("/author/login").and_then(Value::as_str);
    if expected.is_none()
        || expected != actual
        || node.get("__typename").and_then(Value::as_str)
            != Some(if issue {
                "IssueComment"
            } else {
                "PullRequestReviewComment"
            })
        || !viewer
            .zip(author)
            .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
    {
        return Err(ForgeError::WritePrecondition);
    }
    let (name, doc, field) = if issue {
        (
            "DeleteIssueComment",
            "mutation DeleteIssueComment($id:ID!){deleteIssueComment(input:{id:$id}){clientMutationId}}",
            "deleteIssueComment",
        )
    } else {
        (
            "DeleteReviewComment",
            "mutation DeleteReviewComment($id:ID!){deletePullRequestReviewComment(input:{id:$id}){clientMutationId}}",
            "deletePullRequestReviewComment",
        )
    };
    let result = cx
        .graphql(Graphql::new("deleteComment", doc, name, json!({"id":id})))
        .await
        .map_err(|_| ForgeError::Transport)?;
    if !result.get(field).is_some_and(|v| {
        v.get("clientMutationId")
            .is_some_and(|x| x.is_null() || x.is_string())
    }) {
        return Err(ForgeError::Transport);
    }
    Ok(json!({}))
}

pub(super) async fn set_file_viewed(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let path = params
        .get("path")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.encode_utf16().count() <= 4096)
        .ok_or(ForgeError::Transport)?;
    let viewed = params
        .get("viewed")
        .and_then(Value::as_bool)
        .ok_or(ForgeError::Transport)?;
    let repo = params
        .get("repository")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    let (owner, name) = super::selector(repo);
    let number = params
        .get("number")
        .and_then(Value::as_u64)
        .ok_or(ForgeError::Transport)?;
    let mut variables = json!({"owner":owner,"name":name,"number":number});
    let mut found = false;
    for _ in 0..5 {
        let result = cx.graphql(Graphql::new("getPullRequestFilesViewed", "query PullRequestFilesViewed($owner:String!$name:String!$number:Int!$after:String){goatRateLimit:rateLimit{cost} repository(owner:$owner name:$name){pullRequest(number:$number){files(first:100 after:$after){pageInfo{hasNextPage endCursor}nodes{path viewerViewedState}}}}}", "PullRequestFilesViewed", variables.clone())).await.map_err(|_| ForgeError::WritePrecondition)?;
        let files = result
            .pointer("/repository/pullRequest/files")
            .ok_or(ForgeError::WritePrecondition)?;
        if !files.is_null() {
            let nodes = files.get("nodes").ok_or(ForgeError::WritePrecondition)?;
            if let Some(nodes) = nodes.as_array() {
                for node in nodes.iter().filter(|n| !n.is_null()) {
                    let p = node
                        .get("path")
                        .and_then(Value::as_str)
                        .ok_or(ForgeError::WritePrecondition)?;
                    if !matches!(
                        node.get("viewerViewedState").and_then(Value::as_str),
                        Some("VIEWED" | "UNVIEWED" | "DISMISSED")
                    ) {
                        return Err(ForgeError::WritePrecondition);
                    }
                    if p == path {
                        found = true;
                    }
                }
            } else if !nodes.is_null() {
                return Err(ForgeError::WritePrecondition);
            }
        }
        if files.is_null() {
            break;
        }
        let info = files.get("pageInfo").ok_or(ForgeError::WritePrecondition)?;
        let next = info
            .get("hasNextPage")
            .and_then(Value::as_bool)
            .ok_or(ForgeError::WritePrecondition)?;
        let end = info.get("endCursor").ok_or(ForgeError::WritePrecondition)?;
        if !end.is_null() && !end.is_string() {
            return Err(ForgeError::WritePrecondition);
        }
        let cursor = end.as_str();
        if !next || cursor.is_none() {
            break;
        }
        variables["after"] = json!(cursor);
    }
    if !found {
        return Err(ForgeError::WritePrecondition);
    }
    let id = node_id(cx, params, "setPullRequestFilesViewed").await?;
    let result = cx.graphql(Graphql::new("setPullRequestFilesViewed", "mutation SetFileViewed($_0_pullRequestId:ID!$_0_path:String!$_0_viewed:Boolean!){_0_markFileAsViewed:markFileAsViewed(input:{pullRequestId:$_0_pullRequestId path:$_0_path})@include(if:$_0_viewed){clientMutationId}_0_unmarkFileAsViewed:unmarkFileAsViewed(input:{pullRequestId:$_0_pullRequestId path:$_0_path})@skip(if:$_0_viewed){clientMutationId}}", "SetFileViewed", json!({"_0_pullRequestId":id,"_0_path":path,"_0_viewed":viewed}))).await.map_err(|_| ForgeError::Transport)?;
    if !result.is_object() {
        return Err(ForgeError::Transport);
    }
    for field in ["_0_markFileAsViewed", "_0_unmarkFileAsViewed"] {
        if result.get(field).is_some_and(|v| {
            !v.is_null()
                && !v
                    .get("clientMutationId")
                    .is_some_and(|id| id.is_null() || id.is_string())
        }) {
            return Err(ForgeError::Transport);
        }
    }
    Ok(json!({}))
}
