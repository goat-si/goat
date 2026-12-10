use super::super::{
    api,
    core::ChangeRequest,
    mapping::Key,
    transport::{Ctx, Rest, raw_failure},
};
use crate::forge::ForgeError;
use serde_json::{Value, json};
use std::collections::HashSet;

fn id(v: &Value) -> Option<u64> {
    v.as_u64().filter(|n| *n > 0 && *n <= 9_007_199_254_740_991)
}
fn text(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| {
        !s.is_empty() && s.len() <= 256 && s.trim() == *s && !s.chars().any(char::is_control)
    })
}
async fn get(
    cx: &Ctx,
    operation: &'static str,
    path: String,
    cap: usize,
) -> Result<Value, ForgeError> {
    let reply = cx
        .rest(Rest::get(operation, path).max_bytes(cap))
        .await
        .map_err(|e| raw_failure(&e))?;
    if reply.status != 200 || reply.invalid_utf8() {
        return Err(ForgeError::Transport);
    }
    reply.json().ok_or(ForgeError::Transport)
}
fn belongs(run: &Value, key: &Key<'_>, detail: &ChangeRequest, head: &str) -> bool {
    let Some(repo) = detail.head_repository_name_with_owner.as_deref() else {
        return false;
    };
    if detail.head_branch.is_empty() {
        return false;
    }
    id(&run["id"]).is_some()
        && run["head_sha"] == head
        && run["status"] == "waiting"
        && run["repository"]["full_name"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(key.repository))
        && run["head_repository"]["full_name"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(repo))
        && run["head_branch"] == detail.head_branch
        && run["pull_requests"].is_array()
        && match run["event"].as_str() {
            Some("push") => true,
            Some("pull_request" | "pull_request_target") => {
                run["pull_requests"].as_array().is_some_and(|a| {
                    a.is_empty() || a.iter().any(|v| v["number"].as_u64() == Some(key.number))
                })
            }
            _ => false,
        }
}
pub(super) async fn read(
    cx: &Ctx,
    key: &Key<'_>,
    detail: &ChangeRequest,
    head: &str,
) -> Result<Value, ForgeError> {
    if !(40..=64).contains(&head.len()) || !head.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(ForgeError::Transport);
    }
    let prefix = api::repo_route(key.repository).ok_or(ForgeError::Transport)?;
    if !key
        .repository
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"/_.-".contains(&b))
    {
        return Err(ForgeError::Transport);
    }
    let raw = get(
        cx,
        "readDeployments",
        format!("{prefix}/deployments?sha={head}&per_page=31"),
        2_000_000,
    )
    .await?;
    let entries = raw.as_array().ok_or(ForgeError::Transport)?;
    let mut deployments = Vec::new();
    let mut seen = HashSet::new();
    for entry in entries.iter().take(30) {
        let ident = id(&entry["id"]).ok_or(ForgeError::Transport)?;
        let env = text(&entry["environment"]).ok_or(ForgeError::Transport)?;
        if entry["sha"] != head || !seen.insert(ident) {
            return Err(ForgeError::Transport);
        }
        let statuses = get(
            cx,
            "readDeploymentStatus",
            format!("{prefix}/deployments/{ident}/statuses?per_page=1"),
            256_000,
        )
        .await?;
        let statuses = statuses
            .as_array()
            .filter(|a| a.len() <= 1)
            .ok_or(ForgeError::Transport)?;
        let status = statuses.first();
        let state = match status {
            Some(v) => Some(text(&v["state"]).ok_or(ForgeError::Transport)?),
            None => None,
        };
        let url = status
            .and_then(|v| v["environment_url"].as_str())
            .filter(|s| s.len() <= 2048)
            .and_then(|s| url::Url::parse(s).ok())
            .filter(|u| u.scheme() == "https" && u.username().is_empty() && u.password().is_none())
            .map(|u| u.to_string());
        deployments.push(json!({"id":ident,"environment":env,"state":state,"environmentUrl":url}));
    }
    let runs = get(
        cx,
        "readWaitingRuns",
        format!("{prefix}/actions/runs?head_sha={head}&status=waiting&per_page=31"),
        2_000_000,
    )
    .await?;
    let rows = runs["workflow_runs"]
        .as_array()
        .ok_or(ForgeError::Transport)?;
    let total = runs["total_count"]
        .as_u64()
        .filter(|n| *n <= 9_007_199_254_740_991 && *n >= rows.len() as u64)
        .ok_or(ForgeError::Transport)?;
    let mut truncated = entries.len() > 30
        || rows.len() > 30
        || total > 30
        || (detail.head_repository_name_with_owner.is_none() && total > 0);
    let mut pending = Vec::new();
    let mut seen_runs = HashSet::new();
    for run in rows.iter().take(30) {
        let ident = id(&run["id"]);
        if !belongs(run, key, detail, head) || ident.is_none() {
            truncated = true;
            continue;
        }
        let Some(ident) = ident else { continue };
        if !seen_runs.insert(ident) {
            truncated = true;
            continue;
        }
        let reviews = get(
            cx,
            "readPendingDeployments",
            format!("{prefix}/actions/runs/{ident}/pending_deployments"),
            256_000,
        )
        .await?;
        let reviews = reviews.as_array().ok_or(ForgeError::Transport)?;
        let mut environments = HashSet::new();
        let mut mapped = Vec::new();
        for review in reviews.iter().take(30) {
            let env_id = id(&review["environment"]["id"]).ok_or(ForgeError::Transport)?;
            let name = text(&review["environment"]["name"]).ok_or(ForgeError::Transport)?;
            let approve = review["current_user_can_approve"]
                .as_bool()
                .ok_or(ForgeError::Transport)?;
            if !environments.insert(env_id) {
                return Err(ForgeError::Transport);
            }
            mapped.push(json!({"runId":ident,"environments":[{"id":env_id,"name":name}],"canApprove":approve}));
        }
        if reviews.len() > 30 {
            truncated = true;
            continue;
        }
        for value in mapped {
            if pending.len() == 30 {
                truncated = true;
                break;
            }
            pending.push(value);
        }
    }
    Ok(
        json!({"headSha":head,"deployments":deployments,"pendingReviews":pending,"truncated":truncated}),
    )
}
