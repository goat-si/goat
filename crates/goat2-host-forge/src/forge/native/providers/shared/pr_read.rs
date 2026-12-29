//! Shared `pr_read` input encoding and reuse of `crate::forge::pr_read_decode`.

use serde_json::{Value, json};

use super::list_scope::cwd_str;
use crate::forge::{ForgeError, PrReadParams, PullRequestRef};

pub(crate) fn base_params(request: &PullRequestRef) -> Result<Value, ForgeError> {
    Ok(json!({
        "cwd": cwd_str(&request.cwd)?,
        "host": request.host,
        "repository": request.repository,
        "number": request.number.get(),
    }))
}

pub(crate) fn pr_read_input(
    request: &PullRequestRef,
    params: &PrReadParams,
) -> Result<(&'static str, Value), ForgeError> {
    let mut input = base_params(request)?;
    let method = match params {
        PrReadParams::Issue => "issue.get",
        PrReadParams::IssueComments { page } => {
            input["page"] = json!(page);
            "issue.comments"
        }
        PrReadParams::IssueSearch { input: search } => {
            input["page"] = json!(search.page);
            if let Some(offset) = search.offset {
                input["offset"] = json!(offset);
            }
            if let Some(created_since) = &search.created_since {
                input["createdSince"] = json!(created_since);
            }
            if let Some(account_id) = &search.expected_account_id {
                input["expectedAccountId"] = json!(account_id);
            }
            input["state"] = json!(search.state);
            input["query"] = json!(search.query);
            input["labels"] = json!(search.labels);
            input["assignedToMe"] = json!(search.assigned_to_me);
            "issue.search"
        }
        PrReadParams::CheckoutInfo => "pr.checkout_info",
        PrReadParams::Timeline => "pr.timeline",
        PrReadParams::ViewedFiles => "pr.viewed_files",
        PrReadParams::CheckLog { check_url } => {
            input["checkUrl"] = json!(check_url);
            "pr.check_log"
        }
        PrReadParams::WorkflowRuns {
            run_id,
            include_workflows,
        } => {
            if let Some(id) = run_id {
                input["runId"] = json!(id);
            }
            if *include_workflows {
                input["includeWorkflows"] = json!(true);
            }
            "pr.workflow_runs"
        }
        PrReadParams::Deployments => "pr.deployments",
        PrReadParams::BuildArtifacts { query } => {
            input["query"] = json!(query);
            "pr.build_artifacts"
        }
        PrReadParams::DiffBatch { cursor, paths } => {
            if let Some(v) = cursor {
                input["cursor"] = json!(v);
            }
            if let Some(v) = paths {
                input["paths"] = json!(v);
            }
            "pr.diff_batch"
        }
        PrReadParams::Diff {
            cursor,
            commit,
            path,
            revision,
        } => {
            if let Some(v) = cursor {
                input["cursor"] = json!(v);
            }
            if let Some(v) = commit {
                input["commit"] = json!(v);
            }
            if let Some(v) = path {
                input["path"] = json!(v);
            }
            if let Some((base, head)) = revision {
                input["revision"] = json!({"baseSha": base, "headSha": head});
            }
            "pr.diff"
        }
        PrReadParams::Contents {
            commit,
            change_type,
            old_path,
            new_path,
        } => {
            if let Some(v) = commit {
                input["commit"] = json!(v);
            }
            input["changeType"] = json!(change_type);
            input["oldPath"] = json!(old_path);
            input["newPath"] = json!(new_path);
            "pr.diff_file_contents"
        }
    };
    Ok((method, input))
}
