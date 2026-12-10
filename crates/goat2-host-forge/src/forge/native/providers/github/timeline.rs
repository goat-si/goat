//! `pr.timeline` (helper `prReaders.timeline`).
//!
//! Owner: GitHub lane worker W4. Scaffold: every handler answers `Unavailable` until ported.

use serde_json::{Value, json};

use super::activity_read::{ActivityKey, raw_activity_first, review_threads_first};
use super::transport::{Ctx, GhError, fixed_failure};
use crate::forge::ForgeError;

/// Apply the helper's aggregate JSON budget to optional review hunk metadata.
/// Comments remain intact when a hunk is removed.
pub(crate) fn bound_review_hunks(value: &mut Value, mut budget: usize) {
    for key in ["reviewThreads", "overviewThreads"] {
        let Some(threads) = value.get_mut(key).and_then(Value::as_array_mut) else {
            continue;
        };
        for thread in threads {
            let Some(comments) = thread.get_mut("comments").and_then(Value::as_array_mut) else {
                continue;
            };
            for comment in comments {
                let Some(object) = comment.as_object_mut() else {
                    continue;
                };
                let Some(hunk) = object.get("diffHunk").and_then(Value::as_str) else {
                    continue;
                };
                let size = if hunk.len() > 8192 {
                    None
                } else {
                    serde_json::to_vec(hunk).ok().map(|v| v.len() + 96)
                };
                match size {
                    Some(size) if size <= budget => budget -= size,
                    _ => {
                        object.remove("diffHunk");
                        object.remove("originalStartLine");
                        object.remove("originalLine");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "timeline_tests.rs"]
mod tests;

fn actor(value: &Value) -> Value {
    let Some(login) = value
        .get("login")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Value::Null;
    };
    let trim = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let mut result = json!({"login":login,"name":trim("name"),"avatarUrl":trim("avatarUrl")});
    if value["__typename"] == "Bot" {
        result["isBot"] = json!(true);
    }
    result
}

pub(crate) async fn rpc_timeline(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let key = ActivityKey::from_params(params).ok_or(ForgeError::Transport)?;
    // Both v1 reads start together; recorded first requests arrive activity then review threads.
    let (activity, reviews) =
        tokio::join!(raw_activity_first(cx, &key), review_threads_first(cx, &key));
    let activity = activity.map_err(|e| fixed_failure(&e))?;
    let pr = activity
        .pointer("/repository/pullRequest")
        .filter(|v| v.is_object())
        .ok_or(ForgeError::Transport)?;
    match reviews {
        Err(ref e) if e.is_rate_limited() || matches!(e, GhError::Fence(_)) => {
            return Err(fixed_failure(e));
        }
        Ok(_) => return Err(ForgeError::Unavailable),
        Err(_) => {}
    }
    let commits = pr
        .pointer("/commits/nodes")
        .and_then(Value::as_array)
        .ok_or(ForgeError::Transport)?;
    if !commits.is_empty() {
        return Err(ForgeError::Unavailable);
    }
    let mut remarks = Vec::new();
    for (field, kind) in [("comments", "issue-comment"), ("reviews", "review")] {
        let connection = &pr[field];
        if connection
            .pointer("/pageInfo/hasNextPage")
            .and_then(Value::as_bool)
            != Some(false)
        {
            return Err(ForgeError::Unavailable);
        }
        for item in connection
            .get("nodes")
            .and_then(Value::as_array)
            .ok_or(ForgeError::Transport)?
        {
            if item.is_null() || item["isMinimized"] == true {
                continue;
            }
            let body = item
                .get("body")
                .and_then(Value::as_str)
                .ok_or(ForgeError::Transport)?;
            let time = if field == "reviews" {
                item.get("submittedAt").and_then(Value::as_str)
            } else {
                item.get("createdAt").and_then(Value::as_str)
            };
            let Some(time) = time else { continue };
            let state = item.get("state").and_then(Value::as_str);
            if field == "reviews"
                && body.trim().is_empty()
                && !state
                    .is_some_and(|s| ["APPROVED", "CHANGES_REQUESTED", "DISMISSED"].contains(&s))
            {
                continue;
            }
            let id = item
                .get("id")
                .and_then(Value::as_str)
                .ok_or(ForgeError::Transport)?;
            remarks.push(json!({"id":id,"kind":kind,"author":actor(&item["author"]),"body":body,"createdAt":time,"editedAt":item["lastEditedAt"],"url":item["url"],"path":null,"reviewState":state,"reactions":[],"canEdit":null}));
            if let Some(last) = remarks.last_mut().and_then(Value::as_object_mut) {
                last.remove("canEdit");
            }
        }
    }
    remarks.sort_by(|a, b| a["createdAt"].as_str().cmp(&b["createdAt"].as_str()));
    let count = remarks.len();
    let mut result = json!({"author":actor(&pr["author"]),"reviewers":[],"reactions":[],"commits":[],"comments":remarks,"commentCount":count,"commentsTruncated":true,"reviewThreadsTruncated":true,"reviewThreads":[]});
    bound_review_hunks(&mut result, 128 * 1024);
    Ok(result)
}
