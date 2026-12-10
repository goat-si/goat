//! Check-context pagination and workflow run reads used by the core PR snapshot.
use super::super::api;
use super::super::transport::{Ctx, GhError, Graphql, Rest};
use super::{Check, query};
use serde_json::{Value, json};

fn contexts(pr: &Value) -> Option<&Value> {
    pr.pointer("/commits/nodes/0/commit/statusCheckRollup/contexts")
}

pub(super) async fn read(
    cx: &Ctx,
    host: &str,
    repository: &str,
    number: u64,
    pr: &Value,
) -> Result<(Vec<Check>, Option<String>, bool), GhError> {
    let mut raw = contexts(pr)
        .and_then(|c| c["nodes"].as_array())
        .cloned()
        .unwrap_or_default();
    let mut truncated = false;
    if contexts(pr).is_some_and(|c| c["pageInfo"]["hasNextPage"] == true) {
        let (owner, name) = api::split_repository(repository).ok_or(GhError::Invalid)?;
        raw.clear();
        let mut cursor: Option<String> = None;
        for page_number in 0..10 {
            let mut vars = json!({"owner":owner,"name":name,"number":number,"required":host.eq_ignore_ascii_case("github.com")});
            if let Some(after) = &cursor {
                vars["after"] = json!(after);
            }
            let data = cx
                .graphql(Graphql::new(
                    "getPullRequestDetail",
                    query::CHECKS,
                    "PullRequestCheckContexts",
                    vars,
                ))
                .await?;
            let page = data
                .pointer("/repository/pullRequest")
                .ok_or(GhError::Invalid)?;
            if page["headRefOid"] != pr["headRefOid"] {
                return Err(GhError::Invalid);
            }
            let context = contexts(page);
            if let Some(nodes) = context.and_then(|c| c["nodes"].as_array()) {
                raw.extend(nodes.iter().cloned());
            }
            let next = context
                .and_then(|c| {
                    (c["pageInfo"]["hasNextPage"] == true)
                        .then(|| c["pageInfo"]["endCursor"].as_str())
                        .flatten()
                })
                .map(str::to_owned);
            if next.is_none() {
                break;
            }
            if page_number == 9 {
                truncated = true;
            }
            cursor = next;
        }
    }
    let mut checks: Vec<Check> = Vec::new();
    let mut statuses = Vec::new();
    for check in raw {
        let status = if check["status"]
            .as_str()
            .is_some_and(|s| !s.is_empty() && s != "COMPLETED")
        {
            "pending"
        } else {
            match check["conclusion"]
                .as_str()
                .or_else(|| check["state"].as_str())
            {
                Some("SUCCESS") => "success",
                Some("FAILURE" | "ERROR" | "TIMED_OUT" | "STARTUP_FAILURE") => "failure",
                Some("CANCELLED") => "cancelled",
                Some("PENDING" | "EXPECTED") => "pending",
                Some("ACTION_REQUIRED") => "action-required",
                Some("SKIPPED") => "skipped",
                _ => "neutral",
            }
        };
        statuses.push(status);
        let name = check["name"]
            .as_str()
            .or_else(|| check["context"].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(name) = name {
            checks.push(Check {
                name: name.into(),
                status: status.into(),
                description: check["description"].as_str().map(str::to_owned),
                url: check["detailsUrl"]
                    .as_str()
                    .or_else(|| check["targetUrl"].as_str())
                    .map(str::to_owned),
                required: check["isRequired"].as_bool(),
                placeholder: None,
            });
        }
    }
    let state = if statuses
        .iter()
        .any(|s| matches!(*s, "failure" | "cancelled"))
    {
        Some("failing")
    } else if statuses
        .iter()
        .any(|s| matches!(*s, "pending" | "action-required"))
    {
        Some("pending")
    } else if statuses.contains(&"success") {
        Some("passing")
    } else {
        None
    }
    .map(str::to_owned);
    Ok((checks, state, truncated))
}

pub(super) async fn unfinished(
    cx: &Ctx,
    repository: &str,
    head: &str,
) -> Result<Vec<Check>, GhError> {
    let route = api::repo_route(repository).ok_or(GhError::Invalid)?;
    let request = Rest::get(
        "listUnfinishedWorkflowRuns",
        format!(
            "{route}/actions/runs?head_sha={}&per_page=100",
            api::encode_component(head)
        ),
    )
    .conditional();
    let reply = cx.rest(request).await?;
    let body = reply.json().ok_or(GhError::Invalid)?;
    let runs = body["workflow_runs"].as_array().ok_or(GhError::Invalid)?;
    let mut checks = Vec::new();
    for run in runs {
        if !matches!(
            run["status"].as_str(),
            Some("requested" | "queued" | "pending" | "waiting" | "in_progress")
        ) {
            continue;
        }
        let id = run["id"].as_u64().ok_or(GhError::Invalid)?;
        let name = run["name"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Workflow run {id}"));
        checks.push(Check {
            name,
            status: "pending".into(),
            description: Some("This workflow run has not finished.".into()),
            url: run["html_url"].as_str().map(str::to_owned),
            required: None,
            placeholder: None,
        });
    }
    Ok(checks)
}

/// The helper runs these reads concurrently; replay preserves the recorded request order.
pub(super) async fn approvals(
    cx: &Ctx,
    repository: &str,
    number: u64,
    head: &str,
    branch: &str,
    head_owner: &str,
) -> Result<Vec<Check>, GhError> {
    let (owner, name) = api::split_repository(repository).ok_or(GhError::Invalid)?;
    let mut cursor: Option<String> = None;
    let mut matching = Vec::new();
    let mut count = 0;
    for _ in 0..10 {
        let mut vars = json!({"owner":owner,"name":name,"head":branch});
        if let Some(after) = &cursor {
            vars["after"] = json!(after);
        }
        let mut query = Graphql::new(
            "listWorkflowRunsRequiringApproval",
            query::HEADS,
            "PullRequestHeads",
            vars,
        );
        query.allow_reserve = true;
        let page = cx.graphql(query).await?;
        let connection = page
            .pointer("/repository/pullRequests")
            .ok_or(GhError::Invalid)?;
        let nodes = connection["nodes"].as_array().ok_or(GhError::Invalid)?;
        count += nodes.len();
        matching.extend(
            nodes
                .iter()
                .filter(|n| {
                    n["headRefOid"] == head
                        && n["isCrossRepository"] == true
                        && n["headRepositoryOwner"]["login"]
                            .as_str()
                            .is_some_and(|s| s.eq_ignore_ascii_case(head_owner))
                })
                .cloned(),
        );
        if count > 1000 {
            return Err(GhError::Invalid);
        }
        if connection["pageInfo"]["hasNextPage"] != true {
            break;
        }
        cursor = Some(
            connection["pageInfo"]["endCursor"]
                .as_str()
                .ok_or(GhError::Invalid)?
                .to_owned(),
        );
    }
    let route = api::repo_route(repository).ok_or(GhError::Invalid)?;
    let mut checks = Vec::new();
    for page in 1..=11 {
        let path = format!(
            "{route}/actions/runs?head_sha={}&branch={}&event=pull_request&status=action_required&per_page=100&page={page}",
            api::encode_component(head),
            api::encode_component(branch)
        );
        let reply = cx
            .rest(Rest::get("listWorkflowRunsRequiringApproval", path))
            .await?;
        let body = reply.json().ok_or(GhError::Invalid)?;
        let runs = body["workflow_runs"].as_array().ok_or(GhError::Invalid)?;
        for run in runs {
            let id = run["id"].as_u64().ok_or(GhError::Invalid)?;
            let name = run["name"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("Workflow run {id}"));
            checks.push(Check {
                name,
                status: "action-required".into(),
                description: Some(
                    "A maintainer must approve this workflow before it can run.".into(),
                ),
                url: run["html_url"].as_str().map(str::to_owned),
                required: None,
                placeholder: None,
            });
        }
        if checks.len() > 1000 {
            return Err(GhError::Invalid);
        }
        if runs.len() < 100 {
            break;
        }
    }
    if matching.len() != 1 || matching[0]["number"].as_u64() != Some(number) {
        return Err(GhError::Invalid);
    }
    Ok(checks)
}
