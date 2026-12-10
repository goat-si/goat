//! `pr.watch_fingerprints` (`github-watch-batch.ts`).
//!
//! Owner: GitHub lane worker W5. Scaffold: every handler answers `Unavailable` until ported.

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::api::split_repository;
use super::transport::{Ctx, Graphql, tagged_failure};
use crate::forge::ForgeError;

const QUERY: &str = include_str!("watch_query.graphql");

fn count(v: &Value) -> Option<u64> {
    v.as_u64().filter(|n| *n <= u32::MAX as u64)
}
fn text(v: &Value, max: usize) -> Option<&str> {
    v.as_str()
        .filter(|s| !s.is_empty() && s.encode_utf16().count() <= max)
}
fn digest(v: Value) -> String {
    format!("{:x}", Sha256::digest(v.to_string().as_bytes()))
}
fn edited(v: &Value) -> Option<(u64, String)> {
    let total = count(&v["totalCount"])?;
    let nodes = v["nodes"].as_array().filter(|a| a.len() <= 100)?;
    let mut latest = String::new();
    for node in nodes {
        if !node.is_object() {
            return None;
        }
        let date = &node["lastEditedAt"];
        if !date.is_null() {
            let s = text(date, 64)?;
            if s > latest.as_str() {
                latest = s.to_owned();
            }
        }
    }
    Some((total, latest))
}
fn states(v: &Value) -> Option<String> {
    if v.is_null() {
        return Some(String::new());
    }
    let mut result = Vec::new();
    for item in v.as_array().filter(|a| a.len() <= 32)? {
        let state = text(&item["state"], 64)?;
        let n = count(&item["count"])?;
        if n > 0 {
            result.push(format!("{state}:{n}"));
        }
    }
    result.sort();
    Some(result.join(","))
}
fn fingerprint(repo: &Value, key: &Value, mq: bool) -> Option<Value> {
    let expected = key["repository"].as_str()?;
    if !repo["nameWithOwner"]
        .as_str()?
        .eq_ignore_ascii_case(expected)
    {
        return None;
    }
    let pr = &repo["pullRequest"];
    if pr["number"] != key["number"] {
        return None;
    }
    let state = text(&pr["state"], 32)?;
    let mergeable = text(&pr["mergeable"], 32)?;
    let merge_state = text(&pr["mergeStateStatus"], 32)?;
    let draft = pr["isDraft"].as_bool()?;
    let oid = text(&pr["headRefOid"], 128)?;
    let updated = text(&pr["updatedAt"], 64)?;
    let (comments, comment_edit) = edited(&pr["comments"])?;
    let (reviews, review_edit) = edited(&pr["reviews"])?;
    let threads = count(&pr["reviewThreads"]["totalCount"])?;
    let removals = if mq {
        count(&pr["mergeQueueRemovals"]["filteredCount"])?
    } else {
        0
    };
    let nodes = pr["commits"]["nodes"].as_array().filter(|a| a.len() == 1)?;
    let commit = &nodes[0]["commit"];
    if !commit.is_object() {
        return None;
    }
    let rollup = commit.get("statusCheckRollup")?;
    let contexts = if rollup.is_null() {
        &Value::Null
    } else {
        let contexts = &rollup["contexts"];
        if !contexts.is_object() {
            return None;
        }
        contexts
    };
    let runs = states(&contexts["checkRunCountsByState"])?;
    let statuses = states(&contexts["statusContextCountsByState"])?;
    Some(
        json!({"status": digest(json!([state,mergeable,merge_state,draft,oid,runs,statuses,removals])), "remarks":digest(json!([comments,comment_edit,reviews,review_edit,threads])), "updated":digest(json!([updated]))}),
    )
}

pub(crate) async fn rpc_watch_fingerprints(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    if params.as_object().is_none_or(|o| {
        o.keys().any(|k| {
            !["cwd", "host", "repository", "number", "items", "pauses"].contains(&k.as_str())
        })
    }) || ["cwd", "host", "repository"]
        .iter()
        .any(|k| params[*k].as_str().is_none_or(str::is_empty))
        || params["number"]
            .as_u64()
            .is_none_or(|n| n == 0 || n > u32::MAX as u64)
    {
        return Err(ForgeError::Transport);
    }
    let items = params["items"]
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= 10)
        .ok_or(ForgeError::Transport)?;
    let mq = cx.host.eq_ignore_ascii_case("github.com");
    let mut vars = json!({"mq":mq});
    for index in 0..10 {
        let item = items.get(index);
        let (owner, repo, number) = if let Some(item) = item {
            if item.as_object().is_none_or(|m| m.len() != 2) {
                return Err(ForgeError::Transport);
            }
            let name = item["repository"].as_str().ok_or(ForgeError::Transport)?;
            let (owner, repo) = split_repository(name).ok_or(ForgeError::Transport)?;
            let valid = |s: &str| {
                s.len() <= 100
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
            };
            let number = item["number"]
                .as_u64()
                .filter(|n| *n > 0 && *n <= i32::MAX as u64)
                .ok_or(ForgeError::Transport)?;
            if !valid(owner) || !valid(repo) {
                return Err(ForgeError::Transport);
            }
            (owner, repo, number)
        } else {
            ("unused", "unused", 1)
        };
        vars[format!("o{index}")] = json!(owner);
        vars[format!("r{index}")] = json!(repo);
        vars[format!("n{index}")] = json!(number);
        vars[format!("a{index}")] = json!(item.is_some());
    }
    let response = cx
        .graphql(Graphql::new(
            "watchFingerprintBatch",
            QUERY,
            "PullRequestWatchBatch",
            vars,
        ))
        .await
        .map_err(|e| tagged_failure(&e, ForgeError::Unavailable))?;
    if !response.is_object() {
        return Err(ForgeError::Transport);
    }
    Ok(
        json!({"fingerprints":items.iter().enumerate().map(|(i, key)| fingerprint(&response[format!("p{i}")], key, mq)).collect::<Vec<_>>() }),
    )
}
