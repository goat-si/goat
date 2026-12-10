//! `pr.timeline` (helper `prReaders.timeline`).
//!

use serde_json::{Value, json};

use super::activity_read::{
    ActivityKey, commit_stats, raw_activity_first, review_threads_first, review_threads_requested,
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

fn renders_empty(body: &str) -> bool {
    let mut rest = body;
    let mut visible = String::new();
    while let Some(start) = rest.find("<!--") {
        visible.push_str(&rest[..start]);
        let Some(end) = rest[start + 4..].find("-->") else {
            visible.push_str(&rest[start..]);
            return visible.trim().is_empty();
        };
        rest = &rest[start + 4 + end + 3..];
    }
    visible.push_str(rest);
    visible.trim().is_empty()
}

fn with_avatar(actor: &mut Value, data: Option<&reviews::Reviews>, host: &str) {
    let Some(login) = actor["login"].as_str().map(str::to_owned) else {
        return;
    };
    if data.is_some_and(|d| d.bots.contains(&login)) {
        actor["isBot"] = json!(true);
    }
    if !actor["avatarUrl"].is_null() {
        return;
    }
    let avatar = data
        .and_then(|d| d.avatars.get(&login).cloned())
        .or_else(|| {
            let bytes = login.as_bytes();
            if !bytes.is_empty()
                && bytes.len() <= 39
                && bytes[0].is_ascii_alphanumeric()
                && bytes
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
            {
                Some(format!("https://{host}/{login}.png?size=80"))
            } else {
                None
            }
        });
    if let Some(avatar) = avatar {
        actor["avatarUrl"] = json!(avatar);
    }
}

fn requested_reviewers_refused(error: &GhError) -> bool {
    let GhError::Failed {
        status: 200,
        types,
        paths,
        ..
    } = error
    else {
        return false;
    };
    !types.is_empty()
        && types.len() == paths.len()
        && types.iter().zip(paths).all(|(kind, path)| {
            let Some(path) = path else {
                return false;
            };
            kind.as_deref() == Some("NOT_FOUND")
                && path
                    == &vec![
                        json!("repository"),
                        json!("pullRequest"),
                        json!("baseRef"),
                        json!("compare"),
                    ]
                || kind.as_deref() == Some("FORBIDDEN")
                    && path.len() == 6
                    && path[0] == "repository"
                    && path[1] == "pullRequest"
                    && path[2] == "reviewRequests"
                    && path[3] == "nodes"
                    && path[4].as_u64().is_some()
                    && path[5] == "requestedReviewer"
        })
}

/// Project v1 activity before timeline-specific completion and frame bounding.
pub(super) async fn read_activity(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let key = ActivityKey::from_params(params).ok_or(ForgeError::Transport)?;
    // Both v1 reads start together; recorded first requests arrive activity then review threads.
    let mut reads = cx
        .graphql_all(vec![raw_activity_first(&key), review_threads_first(&key)])
        .await
        .into_iter();
    let activity = reads.next().ok_or(ForgeError::Transport)?;
    let reviews = reads.next().ok_or(ForgeError::Transport)?;
    read_activity_after_first(cx, params, activity, reviews).await
}

/// Continue after sibling first reads have started, preserving Promise.all ordering.
pub(super) async fn read_activity_after_first(
    cx: &Ctx,
    params: &Value,
    activity: Result<Value, GhError>,
    reviews: Result<Value, GhError>,
) -> Result<Value, ForgeError> {
    let key = ActivityKey::from_params(params).ok_or(ForgeError::Transport)?;
    let activity = activity.map_err(|e| fixed_failure(&e))?;
    let pr = activity
        .pointer("/repository/pullRequest")
        .filter(|v| v.is_object())
        .ok_or(ForgeError::Transport)?;
    let mut raw =
        super::activity_read::RawActivity::new(activity.clone()).map_err(|e| fixed_failure(&e))?;
    let mut retry_reviewers = reviews
        .as_ref()
        .err()
        .is_some_and(requested_reviewers_refused);
    let mut reviews = match reviews {
        Err(ref e) if e.is_rate_limited() || matches!(e, GhError::Fence(_)) => {
            return Err(fixed_failure(e));
        }
        Ok(value) => Some(reviews::ReviewRead::new(value)),
        Err(_) => None,
    };
    let commits = pr
        .pointer("/commits/nodes")
        .and_then(Value::as_array)
        .ok_or(ForgeError::Transport)?;
    let mut commit_rows = Vec::new();
    let mut ids = Vec::new();
    for node in commits {
        let commit = &node["commit"];
        if commit["parents"]["totalCount"]
            .as_u64()
            .is_none_or(|n| n <= 1)
        {
            ids.push(
                commit["id"]
                    .as_str()
                    .ok_or(ForgeError::Transport)?
                    .to_owned(),
            );
        }
        let authors = commit["authors"]["nodes"]
            .as_array()
            .ok_or(ForgeError::Transport)?
            .iter()
            .filter_map(|a| {
                let login = a
                    .pointer("/user/login")
                    .and_then(Value::as_str)
                    .or_else(|| a["name"].as_str())
                    .or_else(|| a["email"].as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())?;
                Some(json!({"login":login,"name":a["name"],"avatarUrl":null}))
            })
            .collect::<Vec<_>>();
        commit_rows.push(json!({"oid":commit["oid"],"messageHeadline":commit["messageHeadline"],"committedDate":commit["committedDate"],"authors":authors}));
    }
    let mut stats = None;
    let mut stats_pending = !ids.is_empty();
    while raw.has_next()
        || stats_pending
        || retry_reviewers
        || reviews.as_ref().is_some_and(|r| r.has_next())
    {
        if !raw.has_next() && stats_pending {
            stats_pending = false;
            stats = match commit_stats(cx, &ids).await {
                Ok(value) => Some(value),
                Err(GhError::Fence(error)) => return Err(error),
                Err(_) => None,
            };
        }
        if raw.has_next() {
            raw.next(cx, &key).await.map_err(|e| fixed_failure(&e))?;
        }
        if retry_reviewers {
            retry_reviewers = false;
            match cx.graphql(review_threads_requested(&key, 0)).await {
                Ok(value) => reviews = Some(reviews::ReviewRead::new(value)),
                Err(error) if error.is_rate_limited() || matches!(error, GhError::Fence(_)) => {
                    return Err(fixed_failure(&error));
                }
                Err(_) => reviews = None,
            }
        } else if let Some(reader) = &mut reviews
            && reader.has_next()
            && let Err(error) = reader.next(cx, &key).await
        {
            if error.is_rate_limited() || matches!(error, GhError::Fence(_)) {
                return Err(fixed_failure(&error));
            }
            reviews = None;
        }
    }
    let activity_truncated = raw.truncated();
    let pages = raw.pages;
    let review_data = reviews.and_then(|r| reviews::map(&r.first).ok());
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
    let mut selected_commits = review_data
        .as_ref()
        .map(|r| r.commits.clone())
        .filter(|v| !v.is_empty())
        .unwrap_or(commit_rows);
    if let Some(nodes) = stats.as_ref().and_then(|v| v["nodes"].as_array()) {
        for commit in &mut selected_commits {
            if let Some(stats) = nodes
                .iter()
                .find(|s| s["__typename"] == "Commit" && s["oid"] == commit["oid"])
            {
                for field in ["additions", "deletions"] {
                    if let Some(n) = stats[field].as_i64() {
                        commit[field] = json!(n.max(0));
                    }
                }
            }
        }
    }
    if let Some(data) = &review_data {
        for remark in &mut remarks {
            let Some(id) = remark["id"].as_str().map(str::to_owned) else {
                continue;
            };
            if remark["kind"] == "review"
                && remark["reviewState"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case("dismissed"))
                && remark["body"].as_str().is_some_and(renders_empty)
                && let Some(message) = data.dismissals.get(&id)
            {
                remark["body"] = json!(message);
            }
            if let Some(edited) = data.edited.get(&id) {
                remark["editedAt"] = json!(edited);
            }
            if let Some(reactions) = data.remark_reactions.get(&id) {
                remark["reactions"] = json!(reactions);
            }
        }
    }
    let host = params["host"].as_str().unwrap_or("");
    let mut author = actor(&pr["author"]);
    with_avatar(&mut author, review_data.as_ref(), host);
    for remark in &mut remarks {
        with_avatar(&mut remark["author"], review_data.as_ref(), host);
    }
    for commit in &mut selected_commits {
        if let Some(authors) = commit["authors"].as_array_mut() {
            for author in authors {
                with_avatar(author, review_data.as_ref(), host);
            }
        }
    }
    let count = remarks.len() + review_data.as_ref().map_or(0, |r| r.count);
    let truncated = review_data.as_ref().is_none_or(|r| {
        r.threads_truncated
            || r.threads
                .iter()
                .any(|t| t.get("nextCommentsCursor").is_some())
    }) || activity_truncated;
    let threads_truncated = review_data.as_ref().is_none_or(|r| r.threads_truncated);
    let reviewers = review_data
        .as_ref()
        .map(|r| r.reviewers.clone())
        .unwrap_or_default();
    let reactions = review_data
        .as_ref()
        .map(|r| r.reactions.clone())
        .unwrap_or_default();
    let threads = if let Some(review_data) = review_data {
        remarks.extend(review_data.remarks.iter().cloned());
        let mut threads = review_data.threads.clone();
        for thread in &mut threads {
            if let Some(comments) = thread["comments"].as_array_mut() {
                for comment in comments {
                    with_avatar(&mut comment["author"], Some(&review_data), host);
                }
            }
        }
        for remark in &mut remarks {
            with_avatar(&mut remark["author"], Some(&review_data), host);
        }
        threads
    } else {
        Vec::new()
    };
    remarks.sort_by(|a, b| a["createdAt"].as_str().cmp(&b["createdAt"].as_str()));
    Ok(
        json!({"author":author,"reviewers":reviewers,"reactions":reactions,"commits":selected_commits,"comments":remarks,"commentCount":count,"commentsTruncated":truncated,"reviewThreadsTruncated":threads_truncated,"reviewThreads":threads}),
    )
}

pub(crate) async fn rpc_timeline(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    if params.as_object().is_none_or(|object| {
        object
            .keys()
            .any(|key| !["cwd", "host", "repository", "number"].contains(&key.as_str()))
    }) {
        return Err(ForgeError::Transport);
    }
    let key = ActivityKey::from_params(params).ok_or(ForgeError::Transport)?;
    let activity = super::activity_read::get_change_request_activity(cx, params).await?;
    let mut result = serde_json::to_value(activity).map_err(|_| ForgeError::Transport)?;
    for field in ["reviewThreads", "overviewThreads"] {
        if let Some(threads) = result.get_mut(field).and_then(Value::as_array_mut) {
            reviews::complete(cx, &key, threads).await?;
        }
    }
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
