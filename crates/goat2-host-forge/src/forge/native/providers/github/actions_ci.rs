//! GitHub Actions writes, adapted from the forge helper's github-{rerun,cancel-run,deployments}.
use super::super::{
    api, core,
    transport::{Ctx, Rest, raw_failure},
};
use crate::forge::{ForgeError, native::ForgeMethod};
use serde_json::{Map, Value, json};

#[path = "actions_ci_deploy.rs"]
mod deploy;
#[path = "actions_ci_dispatch.rs"]
mod dispatch;
#[path = "actions_ci_runs.rs"]
mod runs;
#[path = "actions_ci_json.rs"]
mod strict_json;
#[path = "actions_ci_yaml.rs"]
mod strict_yaml;

pub(super) async fn run(
    cx: &Ctx,
    params: &Value,
    input: &Map<String, Value>,
) -> Result<Value, ForgeError> {
    let host = params
        .get("host")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    let repo = params
        .get("repository")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    let number = params
        .get("number")
        .and_then(Value::as_u64)
        .ok_or(ForgeError::Transport)?;
    let detail = core::change_request(cx, host, repo, number)
        .await
        .map_err(|e| raw_failure(&e))?;
    api::verify_pr_url(host, repo, number, &detail.url)?;
    let sha = input
        .get("headSha")
        .and_then(Value::as_str)
        .ok_or(ForgeError::WritePrecondition)?;
    if detail.head_sha.as_deref() != Some(sha)
        || detail.head_branch.is_empty()
        || detail
            .head_repository_name_with_owner
            .as_deref()
            .is_none_or(str::is_empty)
    {
        return Err(ForgeError::WritePrecondition);
    }
    let target = Target {
        host,
        repo,
        number,
        sha,
        branch: &detail.head_branch,
        head_repo: detail
            .head_repository_name_with_owner
            .as_deref()
            .ok_or(ForgeError::WritePrecondition)?,
    };
    match input.get("action").and_then(Value::as_str) {
        Some("rerun-failed-checks") => runs::rerun(cx, &target, &detail.checks, false).await?,
        Some("rerun-all-checks") => runs::rerun(cx, &target, &detail.checks, true).await?,
        Some("cancel-workflow-run") => runs::cancel(cx, &target, input).await?,
        Some("dispatch-workflow") => dispatch::dispatch(cx, &target, input).await?,
        Some("approve-deployment" | "reject-deployment") => {
            deploy::review(cx, &target, input).await?
        }
        _ => return Err(ForgeError::Unavailable),
    }
    Ok(json!({}))
}
struct Target<'a> {
    host: &'a str,
    repo: &'a str,
    number: u64,
    sha: &'a str,
    branch: &'a str,
    head_repo: &'a str,
}
impl Target<'_> {
    fn path(&self) -> Result<String, ForgeError> {
        let (owner, name) = api::split_repository(self.repo).ok_or(ForgeError::Transport)?;
        if [owner, name].iter().any(|part| {
            !part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        }) {
            return Err(ForgeError::Transport);
        }
        Ok(format!("repos/{owner}/{name}"))
    }
    fn valid_sha(&self, lower: bool) -> bool {
        (if lower {
            self.sha.len() == 40
        } else {
            (40..=64).contains(&self.sha.len())
        }) && self
            .sha
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && (!lower || !b.is_ascii_uppercase()))
    }
    fn belongs(&self, run: &Value) -> bool {
        if run["head_branch"].as_str() != Some(self.branch)
            || !run["head_repository"]["full_name"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(self.head_repo))
        {
            return false;
        }
        let Some(prs) = run["pull_requests"].as_array() else {
            return false;
        };
        match run["event"].as_str() {
            Some("push") => true,
            Some("pull_request" | "pull_request_target") => {
                prs.is_empty()
                    || prs
                        .iter()
                        .any(|pr| pr["number"].as_u64() == Some(self.number))
            }
            _ => false,
        }
    }
    fn repository_matches(&self, run: &Value) -> bool {
        run["repository"]["full_name"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(self.repo))
    }
}

#[cfg(test)]
#[path = "actions_ci_tests.rs"]
mod tests;
