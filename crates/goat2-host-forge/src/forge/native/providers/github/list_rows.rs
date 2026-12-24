//! Shared listing rows and GraphQL pagination, ported from gitHubPullRequestJson.ts.
use super::super::{
    api::verify_pr_url,
    transport::{Ctx, GhError, Graphql},
};
use crate::forge::ForgeError;
use serde_json::{Value, json};
use std::collections::HashSet;

const SEARCH: &str = include_str!("list_query.graphql");

pub(crate) fn failure(e: &GhError) -> ForgeError {
    use super::super::transport::{Reason, fixed_failure};
    if let Some(error) = e.fence() {
        return error;
    }
    match e.reason() {
        Reason::Unauthenticated => ForgeError::Unauthenticated,
        Reason::Forbidden => ForgeError::Forbidden,
        _ => fixed_failure(e),
    }
}

#[derive(Debug)]
pub(crate) struct Page {
    pub rows: Vec<Value>,
    pub raw_count: usize,
    pub truncated: bool,
    pub short: bool,
}

pub(crate) async fn search_pages(
    cx: &Ctx,
    q: &str,
    requested: usize,
    operation: &'static str,
    short_stop: bool,
    stats: bool,
) -> Result<Page, GhError> {
    pages(
        cx,
        operation,
        (SEARCH, "PullRequestSearch"),
        |first, after| json!({"q":q,"first":first,"after":after,"stacks":false,"stats":stats}),
        requested,
        short_stop,
        valid_row,
    )
    .await
}

/// Every page of a search document (its text and operation name), keeping the rows `keep` accepts.
pub(super) async fn pages(
    cx: &Ctx,
    operation: &'static str,
    (document, name): (&'static str, &'static str),
    variables: impl Fn(usize, &Option<String>) -> Value,
    requested: usize,
    short_stop: bool,
    keep: impl Fn(&Value) -> bool,
) -> Result<Page, GhError> {
    let mut rows = Vec::new();
    let mut raw_count = 0usize;
    let mut after: Option<String> = None;
    let mut seen = HashSet::new();
    let mut truncated = false;
    let mut short = false;
    for page in 0..100 {
        let first = requested.saturating_sub(raw_count).clamp(1, 100);
        let data = cx
            .graphql(Graphql::new(
                operation,
                document,
                name,
                variables(first, &after),
            ))
            .await?;
        let conn = data
            .get("search")
            .and_then(Value::as_object)
            .ok_or(GhError::Invalid)?;
        let info = conn
            .get("pageInfo")
            .and_then(Value::as_object)
            .ok_or(GhError::Invalid)?;
        let has_next = info
            .get("hasNextPage")
            .and_then(Value::as_bool)
            .ok_or(GhError::Invalid)?;
        let end = info.get("endCursor").ok_or(GhError::Invalid)?;
        if !end.is_null() && !end.is_string() {
            return Err(GhError::Invalid);
        }
        let nodes = conn.get("nodes").ok_or(GhError::Invalid)?;
        let entries = if nodes.is_null() {
            &[][..]
        } else {
            nodes.as_array().ok_or(GhError::Invalid)?.as_slice()
        };
        raw_count += entries.len();
        rows.extend(entries.iter().filter(|r| keep(r)).cloned());
        let next = has_next
            .then(|| end.as_str().unwrap_or("").trim())
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let Some(next) = next else { break };
        if short_stop && entries.len() < first {
            short = true;
            break;
        }
        if entries.is_empty() || page == 99 || !seen.insert(next.clone()) || raw_count >= requested
        {
            truncated = true;
            break;
        }
        after = Some(next);
    }
    Ok(Page {
        rows,
        raw_count,
        truncated,
        short,
    })
}

fn nodes(value: &Value) -> &[Value] {
    value
        .get("nodes")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}
pub(super) fn valid_row(v: &Value) -> bool {
    [
        "title",
        "url",
        "headRefName",
        "baseRefName",
        "state",
        "mergeable",
        "createdAt",
        "updatedAt",
    ]
    .iter()
    .all(|k| v.get(*k).is_some_and(Value::is_string))
        && v.get("number").and_then(Value::as_i64).is_some()
        && v.get("isDraft").and_then(Value::as_bool).is_some()
        && ["OPEN", "CLOSED", "MERGED"].contains(&v["state"].as_str().unwrap_or_default())
        && ["MERGEABLE", "CONFLICTING", "UNKNOWN"]
            .contains(&v["mergeable"].as_str().unwrap_or_default())
        && (v["reviewDecision"].is_null()
            || ["APPROVED", "CHANGES_REQUESTED", "REVIEW_REQUIRED"]
                .contains(&v["reviewDecision"].as_str().unwrap_or_default()))
        && (v["mergedAt"].is_null() || v["mergedAt"].is_string())
        && ["additions", "deletions"]
            .iter()
            .all(|k| v.get(*k).is_none_or(|x| x.as_i64().is_some()))
        && ["latestReviews", "reviewRequests", "labels"]
            .iter()
            .all(|k| {
                v.get(*k)
                    .is_some_and(|c| c.is_null() || valid_connection(c))
            })
        && v.get("commits").is_some_and(valid_connection)
        && valid_nodes(&v["latestReviews"], |r| {
            r["state"].is_string()
                && r["isMinimized"].is_boolean()
                && r.get("author").is_some_and(|a| {
                    a.is_null() || (a["__typename"].is_string() && a["login"].is_string())
                })
        })
        && valid_nodes(&v["reviewRequests"], |r| {
            r.get("requestedReviewer").is_some_and(|a| {
                a.is_null()
                    || (a["__typename"].is_string()
                        && match a["__typename"].as_str() {
                            Some("User") => a["login"].is_string(),
                            Some("Team") => a["slug"].is_string(),
                            _ => true,
                        })
            })
        })
        && valid_nodes(&v["labels"], |l| {
            l["name"].is_string()
                && l["color"].is_string()
                && l.get("description")
                    .is_some_and(|d| d.is_null() || d.is_string())
        })
        && valid_nodes(&v["commits"], |c| {
            c.pointer("/commit/statusCheckRollup").is_some_and(|s| {
                s.is_null()
                    || ["ERROR", "EXPECTED", "FAILURE", "PENDING", "SUCCESS"]
                        .contains(&s["state"].as_str().unwrap_or_default())
            })
        })
        && v.get("author").is_some_and(|a| {
            a.is_null()
                || (a["__typename"].is_string()
                    && a["login"].is_string()
                    && a["avatarUrl"].is_string()
                    && (a["__typename"] != "User"
                        || a.get("name").is_some_and(|n| n.is_null() || n.is_string())))
        })
        && v.pointer("/repository/nameWithOwner")
            .and_then(Value::as_str)
            .is_some()
        && [
            "author",
            "reviewDecision",
            "latestReviews",
            "mergedAt",
            "reviewRequests",
            "labels",
            "commits",
        ]
        .iter()
        .all(|k| v.get(*k).is_some())
}
fn valid_connection(v: &Value) -> bool {
    v.get("nodes").is_some_and(|n| n.is_null() || n.is_array())
}
fn valid_nodes(v: &Value, check: impl Fn(&Value) -> bool) -> bool {
    v.is_null() || nodes(v).iter().all(|entry| entry.is_null() || check(entry))
}
fn trim(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}
pub(crate) fn repo(v: &Value) -> Option<&str> {
    trim(v.pointer("/repository/nameWithOwner"))
}
pub(crate) fn metadata(s: &str) -> bool {
    !s.is_empty()
        && s.encode_utf16().count() <= 512
        && s.trim() == s
        && !s
            .chars()
            .any(|c| ('\0'..='\u{1f}').contains(&c) || c == '\u{7f}')
}

pub(crate) fn summary(cx: &Ctx, repository: &str, row: &Value) -> Result<Value, ForgeError> {
    let number = row["number"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n > 0)
        .ok_or(ForgeError::Transport)?;
    let raw_url = row["url"].as_str().ok_or(ForgeError::Transport)?;
    verify_pr_url(&cx.host, repository, u64::from(number), raw_url)?;
    let url = url::Url::parse(raw_url).map_err(|_| ForgeError::Transport)?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || raw_url.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(ForgeError::Transport);
    }
    let state = match (trim(row.get("mergedAt")), row["state"].as_str()) {
        (Some(_), _) => "merged",
        (_, Some("MERGED")) => "merged",
        (_, Some("CLOSED")) => "closed",
        _ => "open",
    };
    let mergeability = match row["mergeable"].as_str() {
        Some("MERGEABLE") => "mergeable",
        Some("CONFLICTING") => "conflicting",
        _ => "unknown",
    };
    let mut result = json!({"host":cx.host,"repository":repository,"number":number,"url":url.as_str(),"state":state,"title":row["title"],"headBranch":row["headRefName"],"baseBranch":row["baseRefName"],"isDraft":row["isDraft"],"updatedAt":row["updatedAt"],"syncedAt":cx.now_iso(),"additions":row["additions"].as_i64().unwrap_or(0),"deletions":row["deletions"].as_i64().unwrap_or(0),"mergeability":mergeability});
    let labels: Vec<Value> = nodes(&row["labels"])
        .iter()
        .filter(|label| trim(label.get("name")).is_some())
        .take(20)
        .filter_map(|label| {
            let name = trim(label.get("name"))?;
            if name.len() > 512 || name.chars().any(char::is_control) {
                return None;
            }
            let color = trim(label.get("color"));
            if color.is_some_and(|s| s.len() != 6 || !s.bytes().all(|b| b.is_ascii_hexdigit())) {
                return None;
            }
            Some(json!({"name":name,"color":color}))
        })
        .collect();
    result["labels"] = json!(labels);
    if let Some(login) = trim(row.pointer("/author/login")) {
        let author = &row["author"];
        let mut actor = json!({"login":login,"name":trim(author.get("name")),"avatarUrl":trim(author.get("avatarUrl"))});
        if author["__typename"] == "Bot" {
            actor["isBot"] = json!(true);
        }
        result["author"] = actor;
    }
    let mut review = match row["reviewDecision"].as_str() {
        Some("APPROVED") => Some("approved"),
        Some("CHANGES_REQUESTED") => Some("changes-requested"),
        Some("REVIEW_REQUIRED") => Some("review-required"),
        _ => None,
    };
    if !matches!(review, Some("approved" | "changes-requested")) {
        let reviews = nodes(&row["latestReviews"]);
        if reviews
            .iter()
            .any(|r| r["isMinimized"] == false && r["state"] == "CHANGES_REQUESTED")
        {
            review = Some("changes-requested");
        } else if review.is_none()
            && reviews
                .iter()
                .any(|r| r["isMinimized"] == false && r["state"] == "APPROVED")
        {
            review = Some("approved");
        }
    }
    if let Some(review) = review {
        result["reviewDecision"] = json!(review);
    }
    let checks: Vec<&str> = nodes(&row["commits"])
        .iter()
        .filter_map(|c| {
            c.pointer("/commit/statusCheckRollup/state")
                .and_then(Value::as_str)
        })
        .collect();
    let checks_state = if checks.contains(&"FAILURE") || checks.contains(&"ERROR") {
        Some("failing")
    } else if checks.contains(&"PENDING") || checks.contains(&"EXPECTED") {
        Some("pending")
    } else if checks.contains(&"SUCCESS") {
        Some("passing")
    } else {
        None
    };
    if let Some(state) = checks_state {
        result["checksState"] = json!(state);
    }
    Ok(result)
}

pub(crate) async fn fallback_pages(
    cx: &Ctx,
    repository: &str,
    state: &str,
    requested: usize,
) -> Result<Page, GhError> {
    const DOC: &str = include_str!("list_fallback.graphql");
    let (owner, name) = repository.split_once('/').ok_or(GhError::Invalid)?;
    let states = match state {
        "all" => vec!["OPEN", "CLOSED", "MERGED"],
        "open" => vec!["OPEN"],
        "closed" => vec!["CLOSED", "MERGED"],
        _ => vec!["MERGED"],
    };
    let mut rows = Vec::new();
    let mut count = 0;
    let mut after: Option<String> = None;
    let mut seen = HashSet::new();
    let mut truncated = false;
    for page in 0..100 {
        let first = requested.saturating_sub(count).clamp(1, 100);
        let data=cx.graphql(Graphql::new("listPullRequests",DOC,"PullRequestList",json!({"owner":owner,"name":name,"states":states,"first":first,"after":after,"stacks":false,"stats":true}))).await?;
        let repository = data.get("repository").ok_or(GhError::Invalid)?;
        if repository.is_null() {
            break;
        }
        let conn = data
            .pointer("/repository/pullRequests")
            .and_then(Value::as_object)
            .ok_or(GhError::Invalid)?;
        let info = conn
            .get("pageInfo")
            .and_then(Value::as_object)
            .ok_or(GhError::Invalid)?;
        let has_next = info
            .get("hasNextPage")
            .and_then(Value::as_bool)
            .ok_or(GhError::Invalid)?;
        let end = info.get("endCursor").ok_or(GhError::Invalid)?;
        if !end.is_null() && !end.is_string() {
            return Err(GhError::Invalid);
        }
        let nodes = conn.get("nodes").ok_or(GhError::Invalid)?;
        let entries = if nodes.is_null() {
            &[][..]
        } else {
            nodes.as_array().ok_or(GhError::Invalid)?.as_slice()
        };
        count += entries.len();
        rows.extend(entries.iter().filter(|r| valid_row(r)).cloned());
        let next = has_next
            .then(|| end.as_str().unwrap_or("").trim())
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let Some(next) = next else { break };
        if entries.is_empty() || page == 99 || !seen.insert(next.clone()) || count >= requested {
            truncated = true;
            break;
        }
        after = Some(next);
    }
    Ok(Page {
        rows,
        raw_count: count,
        truncated,
        short: false,
    })
}
