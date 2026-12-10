//! Review thread projection for the timeline.
use super::super::activity_read::{
    ActivityKey, review_dismissals, review_thread_comments, review_thread_page,
};
use super::super::transport::{Ctx, GhError, fixed_failure};
use super::actor;
use crate::forge::ForgeError;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub(super) struct Reviews {
    pub threads: Vec<Value>,
    pub remarks: Vec<Value>,
    pub count: usize,
    pub commits: Vec<Value>,
    pub reviewers: Vec<Value>,
    pub reactions: Vec<Value>,
    pub threads_truncated: bool,
    pub dismissals: HashMap<String, String>,
    pub edited: HashMap<String, String>,
    pub remark_reactions: HashMap<String, Vec<Value>>,
    pub avatars: HashMap<String, String>,
    pub bots: HashSet<String>,
}

fn collect_actors(
    value: &Value,
    avatars: &mut HashMap<String, String>,
    bots: &mut HashSet<String>,
) {
    match value {
        Value::Array(items) => {
            for item in items {
                collect_actors(item, avatars, bots);
            }
        }
        Value::Object(object) => {
            if let Some(login) = object.get("login").and_then(clean) {
                if let Some(url) = object.get("avatarUrl").and_then(clean) {
                    avatars.insert(login.to_owned(), url.to_owned());
                }
                if object.get("__typename").and_then(Value::as_str) == Some("Bot") {
                    bots.insert(login.to_owned());
                }
            }
            for item in object.values() {
                collect_actors(item, avatars, bots);
            }
        }
        _ => {}
    }
}

pub(super) struct ReviewRead {
    pub first: Value,
    pages: usize,
    dismissals: usize,
    dismissal_seen: HashSet<String>,
}

impl ReviewRead {
    pub(super) fn new(first: Value) -> Self {
        Self {
            first,
            pages: 1,
            dismissals: 0,
            dismissal_seen: HashSet::new(),
        }
    }

    pub(super) fn has_next(&self) -> bool {
        let threads = self
            .first
            .pointer("/repository/pullRequest/reviewThreads/pageInfo")
            .and_then(cursor);
        let dismissals = self
            .first
            .pointer("/repository/pullRequest/reviewDismissals/pageInfo")
            .and_then(cursor);
        (self.pages < 10 && threads.is_some())
            || (self.dismissals < 10
                && dismissals.is_some_and(|c| !self.dismissal_seen.contains(&c)))
    }

    pub(super) async fn next(&mut self, cx: &Ctx, key: &ActivityKey) -> Result<(), GhError> {
        let threads = self
            .first
            .pointer("/repository/pullRequest/reviewThreads/pageInfo")
            .and_then(cursor);
        let (page, source, target) = if let Some(after) = threads.filter(|_| self.pages < 10) {
            self.pages += 1;
            (
                review_thread_page(cx, key, &after).await?,
                "/repository/pullRequest/reviewThreads",
                "/repository/pullRequest/reviewThreads",
            )
        } else {
            let Some(after) = self
                .first
                .pointer("/repository/pullRequest/reviewDismissals/pageInfo")
                .and_then(cursor)
            else {
                return Ok(());
            };
            if self.dismissals >= 10 || !self.dismissal_seen.insert(after.clone()) {
                return Ok(());
            }
            self.dismissals += 1;
            (
                review_dismissals(cx, key, &after).await?,
                "/repository/pullRequest/timelineItems",
                "/repository/pullRequest/reviewDismissals",
            )
        };
        let connection = page.pointer(source).ok_or(GhError::Invalid)?;
        let entries = connection["nodes"].as_array().ok_or(GhError::Invalid)?;
        let target = self.first.pointer_mut(target).ok_or(GhError::Invalid)?;
        target["nodes"]
            .as_array_mut()
            .ok_or(GhError::Invalid)?
            .extend(entries.iter().cloned());
        target["pageInfo"] = connection["pageInfo"].clone();
        Ok(())
    }
}

fn cursor(info: &Value) -> Option<String> {
    if info["hasNextPage"] == true {
        info["endCursor"].as_str().map(str::to_owned)
    } else {
        None
    }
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
            let comments = thread["comments"]
                .as_array_mut()
                .ok_or(ForgeError::Transport)?;
            for item in &page.comments {
                if item.is_null() {
                    continue;
                }
                if item["isMinimized"] == true {
                    hidden += 1;
                    continue;
                }
                let mapped = map_comment(item, page.viewer.as_deref())?;
                if !comments.iter().any(|c| c["id"] == mapped["id"]) {
                    comments.push(mapped);
                }
            }
            match page.next_cursor {
                Some(next) => cursor = next,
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

fn clean(value: &Value) -> Option<&str> {
    value.as_str().map(str::trim).filter(|v| !v.is_empty())
}

fn reactions(groups: &Value, viewer: Option<&str>) -> Vec<Value> {
    groups.as_array().into_iter().flatten().filter_map(|group| {
        let content = match group["content"].as_str()?.to_ascii_uppercase().as_str() {
            "THUMBS_UP" => "thumbs-up", "THUMBS_DOWN" => "thumbs-down", "LAUGH" => "laugh", "HOORAY" => "hooray", "CONFUSED" => "confused", "HEART" => "heart", "ROCKET" => "rocket", "EYES" => "eyes", _ => return None,
        };
        let logins: Vec<_> = group["reactors"]["nodes"].as_array().into_iter().flatten().filter_map(|v| clean(&v["login"])).collect();
        let count = (group["reactors"]["totalCount"].as_u64().unwrap_or(0) as usize).max(logins.len());
        if count == 0 { return None; }
        let actors: Vec<_> = logins.into_iter().filter(|login| viewer.is_none_or(|v| !v.eq_ignore_ascii_case(login))).collect();
        Some(json!({"content":content,"count":count,"actors":actors,"viewerHasReacted":group["viewerHasReacted"]}))
    }).collect()
}

pub(super) fn map_comment(item: &Value, viewer: Option<&str>) -> Result<Value, ForgeError> {
    let string = |key| {
        item.get(key)
            .and_then(Value::as_str)
            .ok_or(ForgeError::Transport)
    };
    let mut comment = json!({"id":string("id")?,"author":actor(&item["author"]),"body":string("body")?,"createdAt":string("createdAt")?,"editedAt":item["lastEditedAt"],"url":item["url"],"reactions":reactions(&item["reactionGroups"], viewer)});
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
    let mut result = Reviews {
        threads: Vec::new(),
        remarks: Vec::new(),
        count: 0,
        commits: Vec::new(),
        reviewers: Vec::new(),
        reactions: reactions(
            &pr["reactionGroups"],
            first.pointer("/viewer/login").and_then(Value::as_str),
        ),
        threads_truncated: cursor(&pr["reviewThreads"]["pageInfo"]).is_some(),
        dismissals: HashMap::new(),
        edited: HashMap::new(),
        remark_reactions: HashMap::new(),
        avatars: HashMap::new(),
        bots: HashSet::new(),
    };
    collect_actors(pr, &mut result.avatars, &mut result.bots);
    for event in nodes(pr, "reviewDismissals")? {
        if let (Some(id), Some(message)) = (
            clean(&event["review"]["id"]),
            clean(&event["dismissalMessage"]),
        ) {
            result.dismissals.insert(id.to_owned(), message.to_owned());
        }
    }
    for item in nodes(pr, "comments")?.iter().chain(nodes(pr, "reviews")?) {
        let Some(id) = clean(&item["id"]) else {
            continue;
        };
        if let Some(edited) = clean(&item["lastEditedAt"]) {
            result.edited.insert(id.to_owned(), edited.to_owned());
        }
        let mapped = reactions(
            &item["reactionGroups"],
            first.pointer("/viewer/login").and_then(Value::as_str),
        );
        if !mapped.is_empty() {
            result.remark_reactions.insert(id.to_owned(), mapped);
        }
    }
    let mut seen = HashSet::new();
    for reviewer in nodes(pr, "reviewRequests")?
        .iter()
        .map(|v| &v["requestedReviewer"])
        .chain(
            nodes(pr, "latestReviews")?
                .iter()
                .filter(|v| v["isMinimized"] != true)
                .map(|v| &v["author"]),
        )
    {
        let mut mapped = actor(reviewer);
        if mapped.is_null()
            && let Some(login) = clean(&reviewer["combinedSlug"])
        {
            mapped = json!({"login":login,"name":clean(&reviewer["teamName"]),"avatarUrl":clean(&reviewer["teamAvatarUrl"])});
        }
        if let Some(login) = mapped["login"].as_str()
            && seen.insert(login.to_owned())
        {
            result.reviewers.push(mapped);
        }
    }
    for node in nodes(pr, "commits")? {
        let commit = &node["commit"];
        let Some(oid) = commit["oid"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(date) = commit["committedDate"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let authors: Vec<_> = nodes(commit, "authors")?
            .iter()
            .filter_map(|author| {
                let name = clean(&author["name"]);
                let login = clean(&author["user"]["login"]).or(name)?;
                Some(json!({"login":login,"name":name,"avatarUrl":clean(&author["avatarUrl"])}))
            })
            .collect();
        result.commits.push(json!({"oid":oid,"messageHeadline":commit["messageHeadline"],"committedDate":date,"authors":authors}));
    }
    for raw in nodes(pr, "reviewThreads")? {
        if raw.is_null() {
            continue;
        }
        let Some(path) = raw["path"]
            .as_str()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            continue;
        };
        let Some(id) = raw["id"].as_str().map(str::trim).filter(|v| !v.is_empty()) else {
            continue;
        };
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
            let comment =
                map_comment(item, first.pointer("/viewer/login").and_then(Value::as_str))?;
            result.remarks.push(json!({"id":comment["id"],"kind":"review-comment","author":comment["author"],"body":comment["body"],"createdAt":comment["createdAt"],"editedAt":comment["editedAt"],"url":comment["url"],"path":path,"reviewState":null,"reactions":comment["reactions"]}));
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
