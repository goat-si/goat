//! `pr.viewed_files` (helper `getPullRequestViewedFiles`, GraphQL `PullRequestFilesViewed`).
//!
//! Owner: GitHub lane worker W5. Scaffold: every handler answers `Unavailable` until ported.

use serde_json::{Value, json};
use std::collections::HashSet;

use super::api::split_repository;
use super::transport::{Ctx, Graphql, raw_failure};
use crate::forge::ForgeError;

const QUERY: &str = "query PullRequestFilesViewed($owner:String!$name:String!$number:Int!$after:String){goatRateLimit:rateLimit{cost} repository(owner:$owner name:$name){pullRequest(number:$number){files(first:100 after:$after){pageInfo{hasNextPage endCursor}nodes{path viewerViewedState}}}}}";

pub(crate) async fn rpc_viewed_files(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    if params.as_object().is_none_or(|o| {
        o.keys()
            .any(|k| !["cwd", "host", "repository", "number", "pauses"].contains(&k.as_str()))
    }) || ["cwd", "host"]
        .iter()
        .any(|k| params[*k].as_str().is_none_or(str::is_empty))
    {
        return Err(ForgeError::Transport);
    }
    let (owner, name) = params["repository"]
        .as_str()
        .and_then(split_repository)
        .ok_or(ForgeError::Transport)?;
    let number = params["number"]
        .as_u64()
        .filter(|n| *n > 0 && *n <= i32::MAX as u64)
        .ok_or(ForgeError::Transport)?;
    let mut files = Vec::new();
    let mut cursors = HashSet::new();
    let mut after: Option<String> = None;
    for _ in 0..5 {
        let mut variables = json!({"owner":owner,"name":name,"number":number});
        if let Some(cursor) = &after {
            variables["after"] = json!(cursor);
        }
        let response = cx
            .graphql(Graphql::new(
                "getPullRequestFilesViewed",
                QUERY,
                "PullRequestFilesViewed",
                variables,
            ))
            .await
            .map_err(|e| raw_failure(&e))?;
        let connection = &response["repository"]["pullRequest"]["files"];
        if !connection["pageInfo"].is_object()
            || connection["pageInfo"]
                .get("endCursor")
                .is_none_or(|v| !v.is_null() && !v.is_string())
        {
            return Err(ForgeError::Transport);
        }
        let nodes = connection["nodes"]
            .as_array()
            .ok_or(ForgeError::Transport)?;
        let has_next = connection["pageInfo"]["hasNextPage"]
            .as_bool()
            .ok_or(ForgeError::Transport)?;
        for node in nodes {
            let path = node["path"]
                .as_str()
                .filter(|s| !s.is_empty() && s.encode_utf16().count() <= 4096)
                .ok_or(ForgeError::Transport)?;
            let state = match node["viewerViewedState"]
                .as_str()
                .ok_or(ForgeError::Transport)?
            {
                "VIEWED" => "viewed",
                "DISMISSED" => "dismissed",
                "UNVIEWED" => "unviewed",
                _ => return Err(ForgeError::Transport),
            };
            files.push(json!({"path":path,"state":state}));
        }
        if !has_next {
            return Ok(json!({"files":files,"truncated":false}));
        }
        let cursor = connection["pageInfo"]["endCursor"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or(ForgeError::Transport)?
            .to_owned();
        if !cursors.insert(cursor.clone()) {
            return Err(ForgeError::Transport);
        }
        after = Some(cursor);
    }
    Ok(json!({"files":files,"truncated":true}))
}
