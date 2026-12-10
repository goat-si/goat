//! `pr.timeline` (helper `prReaders.timeline`).
//!
//! Owner: GitHub lane worker W4. Scaffold: every handler answers `Unavailable` until ported.

use serde_json::{Value, json};

use super::activity_read::{
    ActivityKey, raw_activity_first, raw_activity_page, review_threads_first,
};
use super::transport::{Ctx, GhError, fixed_failure};
use crate::forge::ForgeError;

#[path = "timeline_reviews.rs"]
mod reviews;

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
    let mut reads = cx
        .graphql_all(vec![raw_activity_first(&key), review_threads_first(&key)])
        .await
        .into_iter();
    let activity = reads.next().ok_or(ForgeError::Transport)?;
    let reviews = reads.next().ok_or(ForgeError::Transport)?;
    let activity = activity.map_err(|e| fixed_failure(&e))?;
    let pr = activity
        .pointer("/repository/pullRequest")
        .filter(|v| v.is_object())
        .ok_or(ForgeError::Transport)?;
    let review_data = match reviews {
        Err(ref e) if e.is_rate_limited() || matches!(e, GhError::Fence(_)) => {
            return Err(fixed_failure(e));
        }
        Ok(value) => Some(reviews::map(&value)?),
        Err(_) => None,
    };
    let commits = pr
        .pointer("/commits/nodes")
        .and_then(Value::as_array)
        .ok_or(ForgeError::Transport)?;
    if !commits.is_empty() {
        return Err(ForgeError::Unavailable);
    }
    let mut pages = vec![activity.clone()];
    let mut with_comments = true;
    let mut with_reviews = true;
    for page_index in 0..10 {
        let page_pr = pages[page_index]
            .pointer("/repository/pullRequest")
            .filter(|v| v.is_object())
            .ok_or(ForgeError::Transport)?;
        let cursor = |field: &str| -> Result<Option<String>, ForgeError> {
            let info = &page_pr[field]["pageInfo"];
            match info.get("hasNextPage").and_then(Value::as_bool) {
                Some(false) => Ok(None),
                Some(true) => Ok(info
                    .get("endCursor")
                    .and_then(Value::as_str)
                    .map(str::to_owned)),
                None => Err(ForgeError::Transport),
            }
        };
        let comments_after = if with_comments {
            cursor("comments")?
        } else {
            None
        };
        let reviews_after = if with_reviews {
            cursor("reviews")?
        } else {
            None
        };
        with_comments = comments_after.is_some();
        with_reviews = reviews_after.is_some();
        if (!with_comments && !with_reviews) || page_index == 9 {
            break;
        }
        pages.push(
            cx.graphql(raw_activity_page(
                &key,
                false,
                with_comments,
                comments_after.as_deref(),
                with_reviews,
                reviews_after.as_deref(),
            ))
            .await
            .map_err(|e| fixed_failure(&e))?,
        );
    }
    let mut remarks = Vec::new();
    for page in &pages {
        let page_pr = page
            .pointer("/repository/pullRequest")
            .ok_or(ForgeError::Transport)?;
        for (field, kind) in [("comments", "issue-comment"), ("reviews", "review")] {
            let connection = &page_pr[field];
            if connection.is_null() {
                continue;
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
                    && !state.is_some_and(|s| {
                        ["APPROVED", "CHANGES_REQUESTED", "DISMISSED"].contains(&s)
                    })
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
    }
    let count = remarks.len() + review_data.as_ref().map_or(0, |r| r.count);
    let truncated = review_data.as_ref().is_none_or(|r| {
        r.threads
            .iter()
            .any(|t| t.get("nextCommentsCursor").is_some())
    }) || with_comments
        || with_reviews;
    let threads_truncated = review_data.is_none();
    let mut threads = if let Some(review_data) = review_data {
        remarks.extend(review_data.remarks);
        review_data.threads
    } else {
        Vec::new()
    };
    reviews::complete(cx, &key, &mut threads).await?;
    remarks.sort_by(|a, b| a["createdAt"].as_str().cmp(&b["createdAt"].as_str()));
    let mut result = json!({"author":actor(&pr["author"]),"reviewers":[],"reactions":[],"commits":[],"comments":remarks,"commentCount":count,"commentsTruncated":truncated,"reviewThreadsTruncated":threads_truncated,"reviewThreads":threads});
    bound_review_hunks(&mut result, 128 * 1024);
    // Reserve 512 bytes for the helper's envelope extras, as in diff framing.
    let fits = |v: &Value| {
        serde_json::to_vec(&json!({"id":100,"result":v}))
            .is_ok_and(|bytes| bytes.len() <= 1_048_576 - 512)
    };
    if !fits(&result) {
        bound_review_hunks(&mut result, 0);
        if !fits(&result) {
            return Err(ForgeError::PayloadTooLarge);
        }
    }
    Ok(result)
}
