//! GitHub Actions and deployment reads.
use super::transport::{Ctx, GhError, Rest, fixed_failure, reason_failure};
use super::{api, core, mapping};
use crate::forge::ForgeError;
use serde_json::{Value, json};
#[path = "ci_artifacts.rs"]
mod artifacts;
#[path = "ci_deployments.rs"]
mod deployments;
#[path = "ci_json.rs"]
mod json;
#[path = "ci_log.rs"]
mod log;
#[cfg(test)]
#[path = "ci_tests.rs"]
mod tests;
#[path = "ci_workflows.rs"]
mod workflows;
#[path = "ci_yaml.rs"]
mod yaml;

/// `parseDispatchWorkflow`: a workflow file's `workflow_dispatch` inputs in the helper's
/// `WorkflowInput` shape, `Ok(None)` when the workflow cannot be dispatched by hand, `Err` for a
/// file the helper's strict YAML parse refuses. Shared by `includeWorkflows` and dispatch-workflow.
pub(crate) fn dispatch_inputs(source: &str) -> Result<Option<Vec<Value>>, ()> {
    if source.len() > 65536 {
        return Err(());
    }
    if source.trim_start().starts_with('{') {
        let document = json::parse(source.as_bytes()).ok_or(())?;
        return yaml::validate_json(&document);
    }
    yaml::parse(source)
}

pub(crate) async fn rpc_workflow_runs(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let mut base = params.clone();
    let obj = base.as_object_mut().ok_or(ForgeError::Transport)?;
    let run_id = obj.remove("runId");
    let include = obj.remove("includeWorkflows");
    let run_id = match run_id {
        None => None,
        Some(v) => Some(
            v.as_u64()
                .filter(|n| *n > 0 && *n <= 9_007_199_254_740_991)
                .ok_or(ForgeError::Transport)?,
        ),
    };
    let include = match include {
        None => false,
        Some(v) => v.as_bool().ok_or(ForgeError::Transport)?,
    };
    let key = mapping::key(&base)?;
    let detail = core::change_request(cx, key.host, key.repository, key.number)
        .await
        .map_err(|e| fixed_failure(&e))?;
    api::verify_pr_url(key.host, key.repository, key.number, &detail.url)?;
    let head = detail
        .head_sha
        .as_deref()
        .filter(|h| (40..=64).contains(&h.len()) && h.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(ForgeError::Transport)?;
    if include
        && !detail
            .head_repository_name_with_owner
            .as_deref()
            .is_some_and(|r| r.eq_ignore_ascii_case(key.repository))
    {
        return Ok(json!({"runs":[],"jobs":[],"workflows":[],"truncated":false}));
    }
    if include {
        return workflows::dispatch_list(cx, &key, head).await;
    }
    workflows::read(cx, &key, head, run_id).await
}

pub(crate) async fn rpc_check_log(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let mut base = params.clone();
    let obj = base.as_object_mut().ok_or(ForgeError::Transport)?;
    let raw = obj
        .remove("checkUrl")
        .and_then(|v| v.as_str().map(str::to_owned))
        .ok_or(ForgeError::Transport)?;
    let key = mapping::key(&base)?;
    let admitted = url::Url::parse(&raw).ok().is_some_and(|u| {
        let authority = match u.port() {
            Some(p) => format!("{}:{p}", u.host_str().unwrap_or_default()),
            None => u.host_str().unwrap_or_default().to_owned(),
        };
        let path: Vec<_> = u
            .path()
            .strip_prefix('/')
            .unwrap_or("")
            .strip_suffix('/')
            .unwrap_or_else(|| u.path().strip_prefix('/').unwrap_or(""))
            .split('/')
            .collect();
        let repo: Vec<_> = key.repository.split('/').collect();
        let id =
            |s: &str| !s.starts_with('0') && !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        u.scheme() == "https"
            && u.username().is_empty()
            && u.password().is_none()
            && u.query().is_none()
            && u.fragment().is_none()
            && authority.eq_ignore_ascii_case(key.host)
            && repo.len() == 2
            && path.len() == 7
            && path[0].eq_ignore_ascii_case(repo[0])
            && path[1].eq_ignore_ascii_case(repo[1])
            && path[2] == "actions"
            && path[3] == "runs"
            && id(path[4])
            && path[5] == "job"
            && id(path[6])
    });
    if !admitted {
        return Ok(json!({"log":null,"detail":"not a GitHub Actions job"}));
    }
    let url = url::Url::parse(&raw).map_err(|_| ForgeError::Transport)?;
    let parts: Vec<_> = url.path().split('/').filter(|s| !s.is_empty()).collect();
    let run = parts.get(4).ok_or(ForgeError::Transport)?;
    let job = parts.get(6).ok_or(ForgeError::Transport)?;
    let detail = core::change_request(cx, key.host, key.repository, key.number)
        .await
        .map_err(|e| fixed_failure(&e))?;
    api::verify_pr_url(key.host, key.repository, key.number, &detail.url)?;
    let head = detail.head_sha.as_deref().ok_or(ForgeError::Transport)?;
    let prefix = api::repo_route(key.repository).ok_or(ForgeError::Transport)?;
    let path = format!("{prefix}/actions/jobs/{job}");
    let reply = cx
        .rest(Rest::get("readCheckJob", &path))
        .await
        .map_err(|e| match e {
            GhError::RateLimited { retry_at, .. } => ForgeError::RateLimited { retry_at },
            _ => super::transport::raw_failure(&e),
        })?;
    let parsed = reply.json().unwrap_or(Value::Null);
    let run_value = parsed.get("run_id").map(|v| {
        v.as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| v.to_string())
    });
    if reply.status != 200
        || head.is_empty()
        || parsed["head_sha"] != head
        || run_value.as_deref() != Some(*run)
    {
        return Ok(json!({"log":null,"detail":"job head does not match pull request"}));
    }
    log::read(cx, key.host, &prefix, job, &path).await
}

pub(crate) async fn rpc_deployments(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let key = mapping::key(params)?;
    let detail = core::change_request(cx, key.host, key.repository, key.number)
        .await
        .map_err(|e| fixed_failure(&e))?;
    api::verify_pr_url(key.host, key.repository, key.number, &detail.url)?;
    let head = detail.head_sha.as_deref().ok_or(ForgeError::Unavailable)?;
    deployments::read(cx, &key, &detail, head).await
}

pub(crate) async fn rpc_build_artifacts(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    let mut base = params.clone();
    let query = base
        .as_object_mut()
        .and_then(|object| object.remove("query"))
        .and_then(|query| serde_json::from_value(query).ok())
        .filter(goat2_contracts::PullRequestArtifactQuery::is_valid)
        .ok_or(ForgeError::BadRequest)?;
    let key = mapping::key(&base)?;
    let detail = core::change_request(cx, key.host, key.repository, key.number)
        .await
        .map_err(|e| reason_failure(&e))?;
    api::verify_pr_url(key.host, key.repository, key.number, &detail.url)?;
    let head = detail
        .head_sha
        .as_deref()
        .filter(|h| (40..=64).contains(&h.len()) && h.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(ForgeError::Transport)?;
    artifacts::read(cx, &key, head, &query).await
}
