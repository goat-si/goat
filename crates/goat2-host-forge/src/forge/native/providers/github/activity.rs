//! GitHub `pr.activity`: provider activity, viewer, detail and check runs.
use super::{
    activity_read::{self, ActivityKey, RawActivity},
    api, core, identity, mapping,
    transport::{Admission, Ctx, Rest, fixed_failure, tagged_failure},
};
use crate::forge::ForgeError;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

#[cfg(test)]
#[path = "activity_tests.rs"]
mod tests;

fn check_rows(value: &Value) -> Result<Vec<Value>, ForgeError> {
    let rows = value
        .get("check_runs")
        .and_then(Value::as_array)
        .ok_or(ForgeError::Transport)?;
    rows.iter().map(|row| {
        let object = row.as_object().ok_or(ForgeError::Transport)?;
        let required = |key| object.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).ok_or(ForgeError::Transport);
        for key in ["conclusion", "started_at", "completed_at", "html_url"] {
            if !object.get(key).is_some_and(|v| v.is_null() || v.is_string()) { return Err(ForgeError::Transport); }
        }
        let app = object.get("app");
        if app.is_some_and(|v| !v.is_null() && !v.is_object()) { return Err(ForgeError::Transport); }
        let author = app.and_then(|a| a.get("slug").and_then(Value::as_str).or_else(|| a.get("name").and_then(Value::as_str)));
        Ok(json!({"id":required("node_id")?,"name":required("name")?,"author":author,"status":required("status")?,"conclusion":row["conclusion"],"startedAt":row["started_at"],"completedAt":row["completed_at"],"url":mapping::safe_http_url(&row["html_url"])}))
    }).collect()
}

fn remark(item: &Value) -> Value {
    json!({"id":item["id"],"kind":item["kind"],"author":item["author"],"body":item["body"],"createdAt":item["createdAt"],"editedAt":item["editedAt"],"url":mapping::safe_http_url(&item["url"]),"path":item["path"],"reviewState":item["reviewState"]})
}

pub(crate) async fn rpc_activity(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    if params.as_object().is_none_or(|o| {
        o.keys()
            .any(|k| !["cwd", "host", "repository", "number"].contains(&k.as_str()))
    }) {
        return Err(ForgeError::Transport);
    }
    let key = ActivityKey::from_params(params).ok_or(ForgeError::Transport)?;
    let host = params["host"].as_str().ok_or(ForgeError::Transport)?;
    let repository = params["repository"].as_str().ok_or(ForgeError::Transport)?;
    // Promise.all admits siblings together; run in recorded order even after one failed.
    let tickets = cx.admit_together(&[
        Admission::graphql("getPullRequestActivity"),
        Admission::rest("getRoutingIdentity"),
        Admission::graphql("getPullRequestDetail"),
    ]);
    let mut tickets = tickets.into_iter();
    let activity_cx = cx.with_ticket(tickets.next().ok_or(ForgeError::Transport)?);
    let viewer_cx = cx.with_ticket(tickets.next().ok_or(ForgeError::Transport)?);
    let detail_cx = cx.with_ticket(tickets.next().ok_or(ForgeError::Transport)?);
    // Start the two provider activity queries before viewer and core, then let
    // their continuations interleave with the sibling provider calls.
    let mut first = activity_cx
        .graphql_all(vec![
            activity_read::raw_activity_first(&key),
            activity_read::review_threads_first(&key),
        ])
        .await
        .into_iter();
    let raw = first.next().ok_or(ForgeError::Transport)?;
    let reviews = first.next().ok_or(ForgeError::Transport)?;
    let captured = std::sync::Mutex::new(None);
    let viewer = identity::routing_identity_interposed(&viewer_cx, false, || async {
        let result = core::change_request(&detail_cx, host, repository, key.number).await;
        *captured
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(result);
    })
    .await
    .map_err(|e| fixed_failure(&e));
    let prior = captured
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let detail = match prior {
        Some(result) => result,
        None => core::change_request(&detail_cx, host, repository, key.number).await,
    }
    .map_err(|e| fixed_failure(&e));
    let mut activity =
        super::timeline::read_activity_after_first(&activity_cx, params, raw, reviews).await?;
    let viewer = viewer?.viewer;
    let detail = detail?;
    api::verify_pr_url(host, repository, key.number, &detail.url)?;
    let head = detail
        .head_sha
        .filter(|s| (40..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(ForgeError::Transport)?;
    let prefix = format!(
        "{}/commits/{}/check-runs",
        api::repo_route(repository).ok_or(ForgeError::Transport)?,
        api::encode_component(&head)
    );
    let mut checks = Vec::new();
    for page in 1..=100 {
        let reply = cx
            .rest(
                Rest::get(
                    "pullRequestWatchCheckRuns",
                    format!("{prefix}?per_page=100&page={page}"),
                )
                .conditional(),
            )
            .await
            .map_err(|e| tagged_failure(&e, ForgeError::Unavailable))?;
        if reply.truncated || reply.invalid_utf8() {
            return Err(ForgeError::Transport);
        }
        let rows = check_rows(&reply.json().ok_or(ForgeError::Transport)?)?;
        let count = rows.len();
        checks.extend(rows);
        if count < 100 {
            break;
        }
        if page == 100 {
            return Err(ForgeError::PayloadTooLarge);
        }
    }
    if activity["commentsTruncated"] == true && activity["reviewThreadsTruncated"] == false {
        let first = cx
            .graphql(activity_read::raw_activity_first(&key))
            .await
            .map_err(|e| tagged_failure(&e, ForgeError::Unavailable))?;
        let mut raw =
            RawActivity::new(first).map_err(|e| tagged_failure(&e, ForgeError::Unavailable))?;
        while raw.has_next() {
            raw.next(cx, &key)
                .await
                .map_err(|e| tagged_failure(&e, ForgeError::Unavailable))?;
        }
        let complete = !raw.truncated();
        let comments = activity["comments"]
            .as_array_mut()
            .ok_or(ForgeError::Transport)?;
        for page in &raw.pages {
            let pr = page
                .pointer("/repository/pullRequest")
                .ok_or(ForgeError::Transport)?;
            for (field, kind, date) in [
                ("comments", "issue-comment", "createdAt"),
                ("reviews", "review", "submittedAt"),
            ] {
                if pr[field].is_null() {
                    continue;
                }
                for item in pr[field]["nodes"].as_array().ok_or(ForgeError::Transport)? {
                    if item.is_null() || item["isMinimized"] == true {
                        continue;
                    }
                    let Some(time) = item[date].as_str() else {
                        continue;
                    };
                    let state = match item["state"].as_str() {
                        Some("APPROVED") => Some("approved"),
                        Some("CHANGES_REQUESTED") => Some("changes-requested"),
                        Some("COMMENTED") => Some("commented"),
                        Some("DISMISSED") => Some("dismissed"),
                        _ => None,
                    };
                    let author = if let Some(login) = item["author"]["login"]
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        let mut a = json!({"login":login,"name":item["author"]["name"],"avatarUrl":item["author"]["avatarUrl"]});
                        if item["author"]["__typename"] == "Bot" {
                            a["isBot"] = json!(true);
                        }
                        a
                    } else {
                        Value::Null
                    };
                    comments.push(json!({"id":item["id"],"kind":kind,"author":author,"body":item["body"],"createdAt":time,"editedAt":item["lastEditedAt"],"url":item["url"],"path":null,"reviewState":state}));
                }
            }
        }
        if complete {
            activity["commentsTruncated"] = json!(false);
        }
    }
    if activity["reviewThreadsTruncated"] == false {
        let threads = activity["reviewThreads"]
            .as_array()
            .ok_or(ForgeError::Transport)?
            .clone();
        let mut extra = Vec::new();
        for thread in threads {
            let Some(mut cursor) = thread["nextCommentsCursor"].as_str().map(str::to_owned) else {
                continue;
            };
            let id = thread["id"].as_str().ok_or(ForgeError::Transport)?;
            let mut seen = HashSet::new();
            let mut tail = HashMap::new();
            let mut order = Vec::new();
            let mut hidden = 0usize;
            loop {
                if seen.len() >= 100 || !seen.insert(cursor.clone()) {
                    return Err(ForgeError::PayloadTooLarge);
                }
                let page = activity_read::review_thread_comments(cx, &key, id, &cursor)
                    .await
                    .map_err(|e| fixed_failure(&e))?;
                for item in page.comments {
                    if item.is_null() {
                        continue;
                    }
                    if item["isMinimized"] == true {
                        hidden += 1;
                        continue;
                    }
                    let id = item["id"].as_str().ok_or(ForgeError::Transport)?.to_owned();
                    if !tail.contains_key(&id) {
                        order.push(id.clone());
                    }
                    let author = if let Some(login) = item["author"]["login"]
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        let mut a = json!({"login":login,"name":item["author"]["name"],"avatarUrl":item["author"]["avatarUrl"]});
                        if item["author"]["__typename"] == "Bot" {
                            a["isBot"] = json!(true);
                        }
                        a
                    } else {
                        Value::Null
                    };
                    tail.insert(id,json!({"id":item["id"],"kind":"review-comment","author":author,"body":item["body"],"createdAt":item["createdAt"],"editedAt":item["lastEditedAt"],"url":item["url"],"path":thread["path"],"reviewState":null}));
                }
                match page.next_cursor {
                    Some(next) => cursor = next,
                    None => break,
                }
            }
            if thread["comments"]
                .as_array()
                .ok_or(ForgeError::Transport)?
                .len()
                + tail.len()
                + hidden
                < thread["commentCount"].as_u64().unwrap_or(0) as usize
            {
                return Err(ForgeError::Transport);
            }
            for id in order {
                if let Some(item) = tail.remove(&id) {
                    extra.push(item);
                }
            }
        }
        let comments = activity["comments"]
            .as_array_mut()
            .ok_or(ForgeError::Transport)?;
        comments.extend(extra);
        let mut unique = HashMap::new();
        let mut result = Vec::new();
        for item in comments.drain(..) {
            let id = item["id"].as_str().ok_or(ForgeError::Transport)?.to_owned();
            if let Some(index) = unique.get(&id) {
                result[*index] = item;
            } else {
                unique.insert(id, result.len());
                result.push(item);
            }
        }
        *comments = result;
    }
    let comments: Vec<_> = activity["comments"]
        .as_array()
        .ok_or(ForgeError::Transport)?
        .iter()
        .map(remark)
        .collect();
    Ok(
        json!({"comments":comments,"commentsTruncated":activity["commentsTruncated"],"reviewThreadsTruncated":activity["reviewThreadsTruncated"].as_bool().unwrap_or(true),"viewer":viewer,"checkRuns":checks}),
    )
}
