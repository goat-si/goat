//! Check-context pagination and workflow run reads used by the core PR snapshot.
use super::super::api;
use super::super::transport::{Ctx, GhError, Graphql, Rest};
use super::{Check, query};
use serde_json::{Value, json};

fn contexts(pr: &Value) -> Option<&Value> {
    pr.pointer("/commits/nodes/0/commit/statusCheckRollup/contexts")
}

fn validate_contexts(pr: &Value, paginated: bool) -> Result<(), GhError> {
    let commits = pr["commits"].get("nodes").ok_or(GhError::Invalid)?;
    if commits.is_null() {
        return Ok(());
    }
    for node in commits.as_array().ok_or(GhError::Invalid)? {
        if node.is_null() {
            continue;
        }
        let rollup = node
            .get("commit")
            .and_then(|v| v.get("statusCheckRollup"))
            .ok_or(GhError::Invalid)?;
        if rollup.is_null() {
            continue;
        }
        let connection = rollup.get("contexts").ok_or(GhError::Invalid)?;
        connection
            .get("pageInfo")
            .and_then(|v| v.get("hasNextPage"))
            .and_then(Value::as_bool)
            .ok_or(GhError::Invalid)?;
        if paginated {
            connection["pageInfo"]
                .get("endCursor")
                .ok_or(GhError::Invalid)?;
        }
        let nodes = connection.get("nodes").ok_or(GhError::Invalid)?;
        if nodes.is_null() {
            continue;
        }
        for check in nodes.as_array().ok_or(GhError::Invalid)? {
            if check.is_null() {
                continue;
            }
            let kind = check
                .get("__typename")
                .and_then(Value::as_str)
                .ok_or(GhError::Invalid)?;
            let fields: &[&str] = match kind {
                "CheckRun" => &[
                    "name",
                    "status",
                    "conclusion",
                    "startedAt",
                    "completedAt",
                    "detailsUrl",
                    "checkSuite",
                ],
                "StatusContext" => &["context", "state", "targetUrl", "createdAt", "description"],
                _ => &[],
            };
            for field in fields {
                check.get(field).ok_or(GhError::Invalid)?;
            }
            for field in match kind {
                "CheckRun" => &["name", "status"][..],
                "StatusContext" => &["context", "state", "createdAt"][..],
                _ => &[][..],
            } {
                check[field].as_str().ok_or(GhError::Invalid)?;
            }
            if let Some(required) = check.get("isRequired") {
                required.as_bool().ok_or(GhError::Invalid)?;
            }
        }
    }
    Ok(())
}

pub(super) async fn read(
    cx: &Ctx,
    host: &str,
    repository: &str,
    number: u64,
    pr: &Value,
) -> Result<(Vec<Check>, Option<String>, bool), GhError> {
    validate_contexts(pr, false)?;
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
            validate_contexts(page, true)?;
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
    let (checks, state) = map_contexts(&raw);
    Ok((checks, state, truncated))
}

fn status(check: &Value) -> &'static str {
    if check["status"]
        .as_str()
        .is_some_and(|s| !s.is_empty() && s != "COMPLETED")
    {
        return "pending";
    }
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
}

fn trimmed<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    value[field]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn map_contexts(raw: &[Value]) -> (Vec<Check>, Option<String>) {
    fn run(check: &Value) -> Option<&Value> {
        check.pointer("/checkSuite/workflowRun")
    }
    let mut newest = std::collections::HashMap::new();
    for check in raw {
        if let Some(run) = run(check)
            && matches!(
                run["event"].as_str(),
                Some("pull_request" | "pull_request_target")
            )
            && let (Some(id), Some(event), Some(number)) = (
                run["workflow"]["id"].as_str(),
                run["event"].as_str(),
                run["runNumber"].as_i64(),
            )
        {
            let name = trimmed(check, "name").unwrap_or("");
            for key in [(id, event, ""), (id, event, name)] {
                newest
                    .entry(key.to_owned())
                    .and_modify(|n: &mut i64| *n = (*n).max(number))
                    .or_insert(number);
            }
        }
    }
    let mut entries: Vec<(String, String, Option<String>, Check)> = Vec::new();
    let mut nameless = Vec::new();
    for check in raw {
        if check.is_null() {
            continue;
        }
        let st = status(check);
        let name = trimmed(check, "name").or_else(|| trimmed(check, "context"));
        let Some(name) = name else {
            nameless.push(st);
            continue;
        };
        let workflow_run = run(check);
        if st == "cancelled"
            && let Some(run) = workflow_run
            && let (Some(id), Some(event), Some(number)) = (
                run["workflow"]["id"].as_str(),
                run["event"].as_str(),
                run["runNumber"].as_i64(),
            )
        {
            let key = (
                id,
                event,
                if check["isRequired"] == true {
                    name
                } else {
                    ""
                },
            );
            if newest.get(&key).is_some_and(|n| *n > number) {
                continue;
            }
        }
        let workflow = workflow_run
            .and_then(|r| trimmed(&r["workflow"], "name"))
            .unwrap_or("")
            .to_owned();
        let timestamp = if st == "pending" {
            Some("9999-12-31T23:59:59Z".to_owned())
        } else {
            trimmed(check, "completedAt")
                .or_else(|| trimmed(check, "startedAt"))
                .filter(|s| *s != "0001-01-01T00:00:00Z")
                .map(str::to_owned)
        };
        let mapped = Check {
            name: name.to_owned(),
            status: st.to_owned(),
            description: trimmed(check, "description").map(str::to_owned),
            url: trimmed(check, "detailsUrl")
                .or_else(|| trimmed(check, "targetUrl"))
                .map(str::to_owned),
            required: check["isRequired"].as_bool(),
            placeholder: None,
        };
        if let Some(index) = entries
            .iter()
            .position(|(w, n, _, _)| *w == workflow && n == name)
        {
            let old = entries[index].2.as_deref();
            let newer = match (timestamp.as_deref(), old) {
                (None, Some(_)) => false,
                (Some(_), None) | (None, None) => true,
                (Some(a), Some(b)) => {
                    match (
                        chrono::DateTime::parse_from_rfc3339(a),
                        chrono::DateTime::parse_from_rfc3339(b),
                    ) {
                        (Ok(a), Ok(b)) => a >= b,
                        _ => a >= b,
                    }
                }
            };
            if newer {
                entries[index] = (workflow, name.to_owned(), timestamp, mapped);
            }
        } else {
            entries.push((workflow, name.to_owned(), timestamp, mapped));
        }
    }
    let mut counts = std::collections::HashMap::new();
    for (_, name, _, _) in &entries {
        *counts.entry(name.clone()).or_insert(0usize) += 1;
    }
    let mut checks: Vec<Check> = entries
        .into_iter()
        .map(|(workflow, name, _, mut check)| {
            if !workflow.is_empty() && counts.get(&name).copied().unwrap_or(0) > 1 {
                check.name = format!("{workflow} / {name}");
            }
            check
        })
        .collect();
    checks.sort_by_key(|c| !matches!(c.status.as_str(), "failure" | "cancelled"));
    let states = checks.iter().map(|c| c.status.as_str()).chain(nameless);
    let states: Vec<&str> = states.collect();
    let state = if states.iter().any(|s| matches!(*s, "failure" | "cancelled")) {
        Some("failing")
    } else if states
        .iter()
        .any(|s| matches!(*s, "pending" | "action-required"))
    {
        Some("pending")
    } else if states.contains(&"success") {
        Some("passing")
    } else {
        None
    }
    .map(str::to_owned);
    (checks, state)
}

pub(super) async fn unfinished(
    cx: &Ctx,
    repository: &str,
    head: &str,
) -> Result<Vec<(u64, Check)>, GhError> {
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
        checks.push((
            id,
            Check {
                name,
                status: "pending".into(),
                description: Some("This workflow run has not finished.".into()),
                url: run["html_url"].as_str().map(str::to_owned),
                required: None,
                placeholder: None,
            },
        ));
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
) -> Result<Vec<(u64, Check)>, GhError> {
    let (owner, name) = api::split_repository(repository).ok_or(GhError::Invalid)?;
    let heads: Result<Vec<Value>, GhError> = async {
        let mut cursor: Option<String> = None;
        let mut matching = Vec::new();
        let mut count = 0;
        for page_number in 0..10 {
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
            if page_number == 9 {
                return Err(GhError::Invalid);
            }
            cursor = Some(
                connection["pageInfo"]["endCursor"]
                    .as_str()
                    .ok_or(GhError::Invalid)?
                    .to_owned(),
            );
        }
        Ok(matching)
    }
    .await;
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
            checks.push((
                id,
                Check {
                    name,
                    status: "action-required".into(),
                    description: Some(
                        "A maintainer must approve this workflow before it can run.".into(),
                    ),
                    url: run["html_url"].as_str().map(str::to_owned),
                    required: None,
                    placeholder: None,
                },
            ));
        }
        if checks.len() > 1000 {
            return Err(GhError::Invalid);
        }
        if runs.len() < 100 {
            break;
        }
    }
    let matching = heads?;
    if matching.len() != 1 || matching[0]["number"].as_u64() != Some(number) {
        return Err(GhError::Invalid);
    }
    Ok(checks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedupes_by_workflow_and_ignores_superseded_cancelled_runs() {
        let context = |workflow: &str,
                       run_number: u64,
                       name: &str,
                       conclusion: &str,
                       time: &str| {
            json!({
                "__typename":"CheckRun", "name":name, "status":"COMPLETED", "conclusion":conclusion,
                "completedAt":time, "isRequired":false,
                "checkSuite":{"workflowRun":{"event":"pull_request","runNumber":run_number,"workflow":{"id":workflow,"name":workflow}}}
            })
        };
        let old = context("build", 1, "compile", "CANCELLED", "2026-12-01T01:00:00Z");
        let new = context("build", 2, "compile", "SUCCESS", "2026-12-01T02:00:00Z");
        let other = context("test", 2, "compile", "FAILURE", "2026-12-01T02:00:00Z");
        let (checks, state) = map_contexts(&[old, new, other]);
        assert_eq!(state.as_deref(), Some("failing"));
        assert_eq!(checks.len(), 2);
        assert_eq!(checks[0].name, "test / compile");
        assert_eq!(checks[1].name, "build / compile");
        assert_eq!(checks[1].status, "success");
    }
}
