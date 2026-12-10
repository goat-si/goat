//! Review writes (v1 `GitLabPullRequestCli.ts` `submitReview`, `gitLabRequestChanges.ts`).

#[path = "review_range.rs"]
mod range;

use super::{Call, api::GlError, model::Obj, reads};
use crate::forge::native::ForgeMethod;
use serde_json::{Value, json};

const SET_REVIEWER: &str = "mutation($projectPath: ID!, $iid: String!, $reviewers: [String!]!) {\n  mergeRequestSetReviewers(\n    input: { projectPath: $projectPath, iid: $iid, reviewerUsernames: $reviewers, operationMode: APPEND }\n  ) { errors }\n}";
const REQUEST_CHANGES: &str = "mutation($projectPath: ID!, $iid: String!) {\n  mergeRequestRequestChanges(input: { projectPath: $projectPath, iid: $iid }) { errors }\n}";

async fn request_changes(call: &Call) -> Result<(), GlError> {
    let viewer = reads::viewer_username(call).await?;
    let target = json!({"projectPath": call.key.repository, "iid": call.key.number.to_string()});
    let mut first = target.clone();
    first["reviewers"] = json!([viewer]);
    for (query, variables) in [(SET_REVIEWER, first), (REQUEST_CHANGES, target)] {
        let result = call.api.graphql(query, variables).await?.json()?;
        let obj = result.as_object().ok_or(GlError::Decode)?;
        if let Some(errors) = obj.get("errors") {
            let errors = errors.as_array().ok_or(GlError::Decode)?;
            for e in errors {
                if !e.get("message").is_some_and(Value::is_string) {
                    return Err(GlError::Decode);
                }
            }
            if !errors.is_empty() {
                return Err(GlError::Decode);
            }
        }
        let data = obj
            .get("data")
            .and_then(Value::as_object)
            .ok_or(GlError::Decode)?;
        if data.is_empty() {
            return Err(GlError::Decode);
        }
        for item in data.values() {
            let item = item.as_object().ok_or(GlError::Decode)?;
            if let Some(errors) = item.get("errors").filter(|v| !v.is_null()) {
                let errors = errors.as_array().ok_or(GlError::Decode)?;
                if !errors.iter().all(Value::is_string) || !errors.is_empty() {
                    return Err(GlError::Decode);
                }
            }
        }
    }
    Ok(())
}

/// v1 `submitReview`, preserving the order of all writes.
pub(crate) async fn submit_review(call: &Call, input: &Obj) -> Result<Value, GlError> {
    let comments = input
        .get("comments")
        .and_then(Value::as_array)
        .ok_or(GlError::Decode)?;
    let verdict = input
        .get("verdict")
        .and_then(Value::as_str)
        .ok_or(GlError::Decode)?;
    let body = input
        .get("body")
        .and_then(Value::as_str)
        .ok_or(GlError::Decode)?;
    let expected = input.get("expectedHeadSha").and_then(Value::as_str);
    let prefetched = if !comments.is_empty() && expected.is_some() {
        let refs = reads::diff_refs(call).await?;
        if Some(refs.head_sha.as_str()) != expected {
            return Err(GlError::Decode);
        }
        Some(refs)
    } else {
        None
    };
    if verdict == "request-changes" {
        request_changes(call).await?;
    }
    if !comments.is_empty() {
        let refs = match prefetched {
            Some(refs) => refs,
            None => reads::diff_refs(call).await?,
        };
        let patches = range::patches(call, comments).await;
        for comment in comments {
            let object = comment.as_object().ok_or(GlError::Decode)?;
            let path = object
                .get("path")
                .and_then(Value::as_str)
                .ok_or(GlError::Decode)?;
            let old = object
                .get("oldPath")
                .and_then(Value::as_str)
                .unwrap_or(path);
            let position = object.get("position").ok_or(GlError::Decode)?;
            let mut pos = json!({"base_sha": refs.base_sha, "head_sha": refs.head_sha, "start_sha": refs.start_sha, "position_type":"text", "old_path":old, "new_path":path});
            range::add_lines(&mut pos, position)?;
            if let Some(start) = object.get("startPosition")
                && let Some(line_range) = range::line_range(path, old, start, position, &patches)?
            {
                pos["line_range"] = line_range;
            }
            let text = object
                .get("body")
                .and_then(Value::as_str)
                .ok_or(GlError::Decode)?;
            call.api
                .mutate(
                    ForgeMethod::Post,
                    &format!("{}/discussions", reads::mr_path(call)),
                    Some(&json!({"body":text, "position":pos})),
                )
                .await?;
        }
    }
    if !body.trim().is_empty() {
        call.api
            .mutate(
                ForgeMethod::Post,
                &format!("{}/notes", reads::mr_path(call)),
                Some(&json!({"body":body})),
            )
            .await?;
    }
    if verdict == "approve" {
        let data = expected.map(|sha| json!({"sha":sha}));
        call.api
            .mutate(
                ForgeMethod::Post,
                &format!("{}/approve", reads::mr_path(call)),
                data.as_ref(),
            )
            .await?;
    }
    Ok(json!({}))
}
