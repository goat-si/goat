//! Review thread projection for the timeline.
use super::super::activity_read::{ActivityKey, review_thread_comments};
use super::super::transport::{Ctx, fixed_failure};
use super::actor;
use crate::forge::ForgeError;
use serde_json::{Value, json};
use std::collections::HashSet;

pub(super) struct Reviews {
    pub threads: Vec<Value>,
    pub remarks: Vec<Value>,
    pub count: usize,
}

/// Complete each thread sequentially, enforcing ownership and the helper's cursor bound.
pub(super) async fn complete(
    cx: &Ctx,
    key: &ActivityKey,
    threads: &mut [Value],
) -> Result<(), ForgeError> {
    for thread in threads {
        let Some(mut cursor) = thread["nextCommentsCursor"].as_str().map(str::to_owned) else {
            continue;
        };
        let id = thread["id"]
            .as_str()
            .ok_or(ForgeError::Transport)?
            .to_owned();
        let mut seen = HashSet::new();
        let mut hidden = 0usize;
        loop {
            if seen.len() >= 100 || !seen.insert(cursor.clone()) {
                return Err(ForgeError::PayloadTooLarge);
            }
            let page = review_thread_comments(cx, key, &id, &cursor)
                .await
                .map_err(|e| fixed_failure(&e))?;
            let pr_id = page
                .pointer("/repository/pullRequest/id")
                .and_then(Value::as_str)
                .ok_or(ForgeError::Transport)?;
            if page.pointer("/node/__typename").and_then(Value::as_str)
                != Some("PullRequestReviewThread")
                || page.pointer("/node/pullRequest/id").and_then(Value::as_str) != Some(pr_id)
            {
                return Err(ForgeError::Transport);
            }
            let connection = page
                .pointer("/node/comments")
                .ok_or(ForgeError::Transport)?;
            let comments = thread["comments"]
                .as_array_mut()
                .ok_or(ForgeError::Transport)?;
            for item in connection["nodes"]
                .as_array()
                .ok_or(ForgeError::Transport)?
            {
                if item.is_null() {
                    continue;
                }
                if item["isMinimized"] == true {
                    hidden += 1;
                    continue;
                }
                let mapped = map_comment(item)?;
                if !comments.iter().any(|c| c["id"] == mapped["id"]) {
                    comments.push(mapped);
                }
            }
            let next = if connection["pageInfo"]["hasNextPage"] == true {
                connection["pageInfo"]["endCursor"].as_str()
            } else {
                None
            };
            match next {
                Some(next) => cursor = next.to_owned(),
                None => break,
            }
        }
        let loaded = thread["comments"]
            .as_array()
            .ok_or(ForgeError::Transport)?
            .len();
        if loaded + hidden < thread["commentCount"].as_u64().unwrap_or(0) as usize {
            return Err(ForgeError::Transport);
        }
        thread
            .as_object_mut()
            .ok_or(ForgeError::Transport)?
            .remove("nextCommentsCursor");
    }
    Ok(())
}

fn nodes<'a>(value: &'a Value, key: &str) -> Result<&'a [Value], ForgeError> {
    value
        .get(key)
        .and_then(|v| v.get("nodes"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or(ForgeError::Transport)
}

pub(super) fn map_comment(item: &Value) -> Result<Value, ForgeError> {
    if item["reactionGroups"]
        .as_array()
        .is_none_or(|v| !v.is_empty())
    {
        return Err(ForgeError::Unavailable);
    }
    let string = |key| {
        item.get(key)
            .and_then(Value::as_str)
            .ok_or(ForgeError::Transport)
    };
    let mut comment = json!({"id":string("id")?,"author":actor(&item["author"]),"body":string("body")?,"createdAt":string("createdAt")?,"editedAt":item["lastEditedAt"],"url":item["url"],"reactions":[]});
    if let Some(hunk) = item["diffHunk"]
        .as_str()
        .filter(|v| !v.is_empty() && v.len() <= 8192)
    {
        comment["diffHunk"] = json!(hunk);
        for key in ["originalStartLine", "originalLine"] {
            if item[key].as_u64().is_some_and(|n| n > 0) {
                comment[key] = item[key].clone();
            }
        }
    }
    if let Some(url) = item
        .pointer("/pullRequestReview/url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        comment["reviewUrl"] = json!(url);
    }
    Ok(comment)
}

pub(super) fn map(first: &Value) -> Result<Reviews, ForgeError> {
    let pr = first
        .pointer("/repository/pullRequest")
        .ok_or(ForgeError::Transport)?;
    // Reject features this reader cannot yet faithfully project instead of hiding them.
    for key in [
        "reviewRequests",
        "latestReviews",
        "commits",
        "comments",
        "reviews",
        "reviewDismissals",
    ] {
        if !nodes(pr, key)?.is_empty() {
            return Err(ForgeError::Unavailable);
        }
    }
    if pr["reactionGroups"]
        .as_array()
        .is_none_or(|v| !v.is_empty())
        || pr["reviewDismissals"]["pageInfo"]["hasNextPage"] != false
        || pr["reviewThreads"]["pageInfo"]["hasNextPage"] != false
    {
        return Err(ForgeError::Unavailable);
    }
    let mut result = Reviews {
        threads: Vec::new(),
        remarks: Vec::new(),
        count: 0,
    };
    for raw in nodes(pr, "reviewThreads")? {
        if raw.is_null() {
            continue;
        }
        let path = raw["path"]
            .as_str()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or(ForgeError::Transport)?;
        let id = raw["id"]
            .as_str()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or(ForgeError::Transport)?;
        let next = if raw["comments"]["pageInfo"]["hasNextPage"] == true {
            raw["comments"]["pageInfo"]["endCursor"]
                .as_str()
                .map(str::to_owned)
        } else {
            None
        };
        let loaded = nodes(raw, "comments")?;
        let mut comments = Vec::new();
        let mut hidden = 0;
        for item in loaded {
            if item.is_null() {
                continue;
            }
            if item["isMinimized"] == true {
                hidden += 1;
                continue;
            }
            let comment = map_comment(item)?;
            result.remarks.push(json!({"id":comment["id"],"kind":"review-comment","author":comment["author"],"body":comment["body"],"createdAt":comment["createdAt"],"editedAt":comment["editedAt"],"url":comment["url"],"path":path,"reviewState":null,"reactions":[]}));
            comments.push(comment);
        }
        if comments.is_empty() && next.is_none() {
            continue;
        }
        let total = raw["comments"]["totalCount"]
            .as_u64()
            .ok_or(ForgeError::Transport)? as usize;
        let count = total.saturating_sub(hidden);
        result.count += count;
        let line = raw["line"].as_u64().filter(|n| *n > 0);
        let mut thread = json!({"id":id,"path":path,"line":line,"side":if raw["diffSide"].as_str().is_some_and(|s| s.eq_ignore_ascii_case("left")) {"left"} else {"right"},"isResolved":raw["isResolved"],"isOutdated":raw["isOutdated"],"comments":comments,"commentCount":count});
        if let Some(next) = next {
            thread["nextCommentsCursor"] = json!(next);
        }
        result.threads.push(thread);
    }
    Ok(result)
}
