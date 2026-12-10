//! GitLab writes (v1 `GitLabPullRequestCli.ts` `runMergeRequestAction` and `updateMergeRequest`).

use super::{
    Call,
    api::{GlError, encode_component},
    mapping,
    model::{self, Obj},
    reads,
};
use crate::forge::native::ForgeMethod;
use serde_json::{Value, json};
use std::time::Duration;

#[path = "actions_credits.rs"]
mod credits;

const MERGE_MESSAGES: &str = "query($fullPath: ID!, $iid: String!) {\n  project(fullPath: $fullPath) {\n    mergeRequest(iid: $iid) { title squashOnMerge defaultMergeCommitMessage defaultSquashCommitMessage }\n  }\n}";

/// v1 `updateMergeRequest`: only supplied fields are sent to GitLab.
pub(crate) async fn update(call: &Call, input: &Obj) -> Result<Value, GlError> {
    let mut body = Obj::new();
    for (source, target) in [
        ("title", "title"),
        ("body", "description"),
        ("maintainerCanModify", "allow_collaboration"),
    ] {
        if let Some(value) = input.get(source) {
            body.insert(target.into(), value.clone());
        }
    }
    call.api
        .mutate(
            ForgeMethod::Put,
            &reads::mr_path(call),
            Some(&Value::Object(body)),
        )
        .await?;
    Ok(json!({}))
}

/// `gitLabDirectAction` rebase, with an injectable delay for tests.
async fn rebase(call: &Call, delay: Duration) -> Result<(), GlError> {
    let path = reads::mr_path(call);
    call.api
        .mutate(
            ForgeMethod::Put,
            &format!("{path}/rebase"),
            Some(&json!({})),
        )
        .await?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while tokio::time::Instant::now() < deadline {
        let state = call
            .api
            .get_json(&format!("{path}?include_rebase_in_progress=true"))
            .await?;
        match state.get("rebase_in_progress").and_then(Value::as_bool) {
            Some(false) if state.get("merge_error").is_none_or(Value::is_null) => return Ok(()),
            Some(true) => tokio::time::sleep(delay).await,
            _ => return Err(GlError::Decode),
        }
    }
    Err(GlError::Timeout)
}

/// `gitLabMergeMessages.ts` validates the GraphQL response before direct transport ignores flags.
async fn read_merge_messages(call: &Call) -> Result<bool, GlError> {
    let v = call
        .api
        .graphql(
            MERGE_MESSAGES,
            json!({"fullPath": call.key.repository, "iid": call.key.number.to_string()}),
        )
        .await?
        .json()?;
    if v.get("errors").is_some() {
        return Err(GlError::Decode);
    }
    let data = v
        .get("data")
        .and_then(Value::as_object)
        .ok_or(GlError::Decode)?;
    let project = data.get("project").ok_or(GlError::Decode)?;
    if project.is_null() {
        return Ok(false);
    }
    let mr = project.get("mergeRequest").ok_or(GlError::Decode)?;
    if mr.is_null() {
        return Ok(false);
    }
    let obj = mr.as_object().ok_or(GlError::Decode)?;
    for k in [
        "title",
        "defaultMergeCommitMessage",
        "defaultSquashCommitMessage",
    ] {
        model::opt_string(obj, k).map_err(|_| GlError::Decode)?;
    }
    let squashes =
        model::opt_bool(obj, "squashOnMerge").map_err(|_| GlError::Decode)? == Some(true);
    let message =
        model::opt_string(obj, "defaultSquashCommitMessage").map_err(|_| GlError::Decode)?;
    let title = model::opt_string(obj, "title").map_err(|_| GlError::Decode)?;
    if let Some(message) = message.filter(|_| squashes) {
        let cleaned = credits::remove(&message)?;
        let cleaned = if cleaned.trim().is_empty() {
            title.unwrap_or_else(|| message.clone())
        } else {
            cleaned
        };
        return Ok(cleaned != message);
    }
    Ok(false)
}

/// v1 `gitLabRevert.ts` `makeRevertMergeRequest`.
async fn revert(call: &Call) -> Result<(), GlError> {
    let mr = call.api.get_json(&reads::mr_path(call)).await?;
    let obj = mr.as_object().ok_or(GlError::Decode)?;
    let title = model::string(obj, "title").map_err(|_| GlError::Decode)?;
    let state = model::string(obj, "state").map_err(|_| GlError::Decode)?;
    let target = model::string(obj, "target_branch").map_err(|_| GlError::Decode)?;
    let merge = model::opt_string(obj, "merge_commit_sha").map_err(|_| GlError::Decode)?;
    let squash = model::opt_string(obj, "squash_commit_sha").map_err(|_| GlError::Decode)?;
    if state != "merged" {
        return Err(GlError::Decode);
    }
    let sha = match model::trimmed(merge.as_deref()).or_else(|| model::trimmed(squash.as_deref())) {
        Some(sha) => sha,
        None => {
            let commits = call
                .api
                .get_json(&format!("{}/commits?per_page=2", reads::mr_path(call)))
                .await?;
            let commits = commits.as_array().ok_or(GlError::Decode)?;
            if commits.len() != 1 {
                return Err(GlError::Decode);
            }
            let sha = commits[0]
                .get("id")
                .and_then(Value::as_str)
                .ok_or(GlError::Decode)?;
            if sha.is_empty() || sha.trim() != sha {
                return Err(GlError::Decode);
            }
            sha.to_owned()
        }
    };
    let branch = format!("revert-{}", sha.chars().take(8).collect::<String>());
    let project = reads::project(call);
    call.api
        .mutate(
            ForgeMethod::Post,
            &format!("{project}/repository/branches"),
            Some(&json!({"branch":branch,"ref":target})),
        )
        .await?;
    let result = async {
        if !(40..=64).contains(&sha.len()) || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(GlError::Decode);
        }
        call.api.mutate(ForgeMethod::Post, &format!("{project}/repository/commits/{sha}/revert"), Some(&json!({"branch":branch}))).await?;
        call.api.mutate(ForgeMethod::Post, &format!("{project}/merge_requests"), Some(&json!({"source_branch":branch,"target_branch":target,"title":format!("Revert \"{title}\""),"description":format!("This reverts merge request !{}",call.key.number),"remove_source_branch":true}))).await?;
        Ok::<(), GlError>(())
    }.await;
    if result.is_err() && branch.len() == 15 && branch[7..].bytes().all(|b| b.is_ascii_hexdigit()) {
        let _ = call
            .api
            .mutate(
                ForgeMethod::Delete,
                &format!(
                    "{project}/repository/branches/{}",
                    encode_component(&branch)
                ),
                None,
            )
            .await;
    }
    result
}

/// v1 `runMergeRequestAction` over `gitlab-direct.ts` `gitLabDirectAction`.
pub(crate) async fn run_action(call: &Call, input: &Obj) -> Result<Value, GlError> {
    let action = input
        .get("action")
        .and_then(Value::as_str)
        .ok_or(GlError::Decode)?;
    let method = input.get("mergeMethod").and_then(Value::as_str);
    let head = input.get("headSha").and_then(Value::as_str);
    if head.is_some()
        && (action == "enable-auto-merge" || method == Some("rebase") || action != "merge")
    {
        return Err(GlError::Decode);
    }
    let path = reads::mr_path(call);
    match action {
        "disable-auto-merge" => {
            let result = call
                .api
                .mutate(
                    ForgeMethod::Post,
                    &format!("{path}/cancel_merge_when_pipeline_succeeds"),
                    None,
                )
                .await?;
            if let Ok(value) = result.json()
                && let Ok(mr) = model::decode_merge_request(&value)
            {
                if !mapping::matches_pull_request_url(&mr.url, &call.key, call.api.origin()) {
                    return Err(GlError::Decode);
                }
                let summary =
                    mapping::to_summary(&call.key, &mr, None, false, &mapping::synced_at())
                        .ok_or(GlError::Decode)?;
                return Ok(json!({"summary":summary}));
            }
        }
        "revert" => revert(call).await?,
        "update-branch" => rebase(call, Duration::from_millis(250)).await?,
        "merge" | "enable-auto-merge" => {
            if method == Some("rebase") {
                rebase(call, Duration::from_millis(250)).await?;
            }
            let sha = match head {
                Some(sha) => sha.to_owned(),
                None => reads::diff_refs(call).await?.head_sha,
            };
            let mut squash = method == Some("squash");
            if input
                .get("removeAgentCreditsOnMerge")
                .and_then(Value::as_bool)
                == Some(true)
            {
                squash |= read_merge_messages(call).await?;
            }
            let mut body = json!({"sha":sha,"auto_merge":action == "enable-auto-merge"});
            if squash {
                body["squash"] = json!(true);
            }
            call.api
                .mutate(ForgeMethod::Put, &format!("{path}/merge"), Some(&body))
                .await?;
        }
        "close" | "reopen" => {
            call.api
                .mutate(
                    ForgeMethod::Put,
                    &path,
                    Some(&json!({"state_event":action})),
                )
                .await?;
        }
        "ready" | "draft" => {
            let mr = call.api.get_json(&path).await?;
            if mr.get("iid").and_then(Value::as_u64) != Some(u64::from(call.key.number)) {
                return Err(GlError::Decode);
            }
            let title = mr
                .get("title")
                .and_then(Value::as_str)
                .ok_or(GlError::Decode)?;
            let prefix = regex::Regex::new(r"(?i)^(?:\[draft\]|\(draft\)|draft:)\s*")
                .map_err(|_| GlError::Decode)?;
            let new_title = if action == "ready" {
                prefix.replace(title, "").into_owned()
            } else if prefix.is_match(title) {
                title.to_owned()
            } else {
                format!("Draft: {title}")
            };
            if new_title.trim().is_empty() {
                return Err(GlError::Decode);
            }
            call.api
                .mutate(ForgeMethod::Put, &path, Some(&json!({"title":new_title})))
                .await?;
        }
        _ => return Err(GlError::Decode),
    }
    Ok(json!({}))
}
