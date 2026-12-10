//! `pr.get`, the v1 `getChangeRequestSummary` GraphQL read.

use super::transport::{Ctx, GhError, Graphql, fixed_failure};
use super::{api, mapping};
use crate::forge::ForgeError;
use serde_json::{Value, json};

const QUERY: &str = "query PullRequestSummary($owner:String!$name:String!$number:Int!$stacks:Boolean!){goatRateLimit:rateLimit{cost} repository(owner:$owner name:$name){pullRequest(number:$number){number title url state isDraft mergeable reviewDecision additions deletions changedFiles updatedAt mergedAt closedAt headRefName baseRefName author{__typename login avatarUrl...on User{name}}latestReviews(first:20){nodes{state isMinimized author{__typename login}}}commits(last:1){nodes{commit{statusCheckRollup{state}}}}stack@include(if:$stacks){number size baseRefName}stackEntry@include(if:$stacks){position}}}}";

fn required<'a>(value: &'a Value, field: &str) -> Result<&'a Value, GhError> {
    value.get(field).ok_or(GhError::Invalid)
}

fn summary_from_pr(pr: &Value, host: &str) -> Result<Value, GhError> {
    for field in [
        "title",
        "url",
        "state",
        "mergeable",
        "updatedAt",
        "headRefName",
        "baseRefName",
    ] {
        required(pr, field)?.as_str().ok_or(GhError::Invalid)?;
    }
    for field in ["number", "additions", "deletions", "changedFiles"] {
        required(pr, field)?.as_i64().ok_or(GhError::Invalid)?;
    }
    required(pr, "isDraft")?.as_bool().ok_or(GhError::Invalid)?;
    for field in [
        "mergedAt",
        "closedAt",
        "author",
        "reviewDecision",
        "latestReviews",
        "commits",
    ] {
        required(pr, field)?;
    }
    for field in ["mergedAt", "closedAt"] {
        let value = &pr[field];
        if !value.is_null() && value.as_str().is_none() {
            return Err(GhError::Invalid);
        }
    }
    if !pr["author"].is_null() && !pr["author"].is_object() {
        return Err(GhError::Invalid);
    }
    if !pr["reviewDecision"].is_null() && pr["reviewDecision"].as_str().is_none() {
        return Err(GhError::Invalid);
    }
    let commits = required(&pr["commits"], "nodes")?;
    if !commits.is_null() {
        for node in commits.as_array().ok_or(GhError::Invalid)? {
            if node.is_null() {
                continue;
            }
            let rollup = required(required(node, "commit")?, "statusCheckRollup")?;
            if !rollup.is_null() && required(rollup, "state")?.as_str().is_none() {
                return Err(GhError::Invalid);
            }
        }
    }
    if !pr["latestReviews"].is_null() {
        let nodes = required(&pr["latestReviews"], "nodes")?;
        if !nodes.is_null() {
            for review in nodes.as_array().ok_or(GhError::Invalid)? {
                if review.is_null() {
                    continue;
                }
                required(review, "state")?
                    .as_str()
                    .ok_or(GhError::Invalid)?;
                required(review, "isMinimized")?
                    .as_bool()
                    .ok_or(GhError::Invalid)?;
                required(review, "author")?;
            }
        }
    }
    let state = if pr["mergedAt"]
        .as_str()
        .is_some_and(|s| !s.trim().is_empty())
        || pr["state"] == "MERGED"
    {
        "merged"
    } else if pr["state"] == "CLOSED" {
        "closed"
    } else {
        "open"
    };
    let mergeability = match pr["mergeable"].as_str() {
        Some("MERGEABLE") => "mergeable",
        Some("CONFLICTING") => "conflicting",
        _ => "unknown",
    };
    let mut out = json!({"number":pr["number"],"title":pr["title"],"url":pr["url"],"state":state,
        "headBranch":pr["headRefName"],"baseBranch":pr["baseRefName"],"isDraft":pr["isDraft"],
        "updatedAt":pr["updatedAt"],"additions":pr["additions"],"deletions":pr["deletions"],
        "changedFiles":pr["changedFiles"],"mergeability":mergeability});
    if let Some(author) = pr["author"].as_object() {
        let login = author
            .get("login")
            .and_then(Value::as_str)
            .ok_or(GhError::Invalid)?
            .trim();
        if !login.is_empty() {
            let trimmed = |field: &str| {
                author
                    .get(field)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            };
            let avatar = trimmed("avatarUrl").map(str::to_owned).or_else(|| {
                (login.len() <= 39
                    && login
                        .as_bytes()
                        .first()
                        .is_some_and(u8::is_ascii_alphanumeric)
                    && login
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-'))
                .then(|| format!("https://{host}/{login}.png?size=80"))
            });
            let mut actor = json!({"login":login,"name":trimmed("name"),"avatarUrl":avatar});
            if author.get("__typename").and_then(Value::as_str) == Some("Bot") {
                actor["isBot"] = json!(true);
            }
            out["author"] = actor;
        }
    }
    let mut review = match pr["reviewDecision"].as_str() {
        Some("APPROVED") => Some("approved"),
        Some("CHANGES_REQUESTED") => Some("changes-requested"),
        Some("REVIEW_REQUIRED") => Some("review-required"),
        _ => None,
    };
    if !matches!(review, Some("approved" | "changes-requested")) {
        let reviews = pr.pointer("/latestReviews/nodes").and_then(Value::as_array);
        if let Some(reviews) = reviews {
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
    }
    if let Some(review) = review {
        out["reviewDecision"] = json!(review);
    }
    let states: Vec<&str> = pr
        .pointer("/commits/nodes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|node| {
            node.pointer("/commit/statusCheckRollup/state")
                .and_then(Value::as_str)
        })
        .collect();
    let checks = if states.iter().any(|s| matches!(*s, "FAILURE" | "ERROR")) {
        Some("failing")
    } else if states.iter().any(|s| matches!(*s, "PENDING" | "EXPECTED")) {
        Some("pending")
    } else if states.contains(&"SUCCESS") {
        Some("passing")
    } else {
        None
    };
    if let Some(checks) = checks {
        out["checksState"] = json!(checks);
    }
    Ok(out)
}

pub(crate) async fn rpc_get(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let key = mapping::key(params)?;
    let (owner, name) =
        api::split_repository(key.repository.trim()).ok_or(ForgeError::Transport)?;
    if key.number > i32::MAX as u64
        || [owner, name].iter().any(|s| {
            !s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
    {
        return Err(ForgeError::Transport);
    }
    let data = cx.graphql(Graphql::new("getPullRequestSummary", QUERY, "PullRequestSummary", json!({"owner":owner,"name":name,"number":key.number,"stacks":key.host.eq_ignore_ascii_case("github.com")}))).await.map_err(|e| fixed_failure(&e))?;
    let repo = data.get("repository").ok_or(ForgeError::Transport)?;
    if repo.is_null() {
        return Err(ForgeError::NotFound);
    }
    let pr = repo.get("pullRequest").ok_or(ForgeError::Transport)?;
    if pr.is_null() {
        return Err(ForgeError::NotFound);
    }
    let value = summary_from_pr(pr, key.host).map_err(|e| fixed_failure(&e))?;
    let url = value["url"].as_str().ok_or(ForgeError::Transport)?;
    // The replay harness substitutes its local origin for an Enterprise host's URLs.
    #[cfg(test)]
    let checked_url = url
        .strip_prefix(&cx.urls.origin)
        .map(|path| format!("https://{}{path}", key.host))
        .unwrap_or_else(|| url.to_owned());
    #[cfg(not(test))]
    let checked_url = url.to_owned();
    api::verify_pr_url(key.host, key.repository, key.number, &checked_url)?;
    mapping::to_summary(&key, &value, &cx.now_iso())
}

#[cfg(test)]
#[path = "summary_tests.rs"]
mod tests;
