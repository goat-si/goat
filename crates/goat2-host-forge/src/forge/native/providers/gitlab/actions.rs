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
async fn rebase(call: &Call, delay: Duration, timeout: Duration) -> Result<(), GlError> {
    let path = reads::mr_path(call);
    call.api
        .mutate(
            ForgeMethod::Put,
            &format!("{path}/rebase"),
            Some(&json!({})),
        )
        .await?;
    let deadline = tokio::time::Instant::now() + timeout;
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

/// v1 `decodeCommitsJson` skips malformed commits and commits without a date.
fn revert_commit(value: &Value) -> Option<String> {
    let obj = value.as_object()?;
    let sha = obj.get("id")?.as_str()?;
    if sha.is_empty() || sha.trim() != sha {
        return None;
    }
    for field in [
        "title",
        "committed_date",
        "created_at",
        "author_name",
        "author_email",
    ] {
        model::opt_string(obj, field).ok()?;
    }
    if let Some(parents) = obj.get("parent_ids")
        && !parents.as_array()?.iter().all(Value::is_string)
    {
        return None;
    }
    if let Some(stats) = model::opt_object(obj, "stats").ok()? {
        for field in ["additions", "deletions"] {
            if let Some(value) = stats.get(field) {
                model::as_int(value).ok()?;
            }
        }
    }
    let date = model::trimmed(obj.get("committed_date").and_then(Value::as_str))
        .or_else(|| model::trimmed(obj.get("created_at").and_then(Value::as_str)));
    date.map(|_| sha.to_owned())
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
            let commits: Vec<_> = commits
                .as_array()
                .ok_or(GlError::Decode)?
                .iter()
                .filter_map(revert_commit)
                .collect();
            if commits.len() != 1 {
                return Err(GlError::Decode);
            }
            commits[0].clone()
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
    let removable = branch.len() == 15 && branch[7..].bytes().all(|b| b.is_ascii_hexdigit());
    // v1 removes the branch on any failure, interruption included (`Effect.onError`): if this
    // future is dropped (cancelled, or past the operation budget) the guard sends the DELETE.
    let mut guard = BranchCleanup {
        api: call.api.clone(),
        path: format!(
            "{project}/repository/branches/{}",
            encode_component(&branch)
        ),
        armed: removable,
    };
    let result = async {
        if !(40..=64).contains(&sha.len()) || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(GlError::Decode);
        }
        call.api.mutate(ForgeMethod::Post, &format!("{project}/repository/commits/{sha}/revert"), Some(&json!({"branch":branch}))).await?;
        call.api.mutate(ForgeMethod::Post, &format!("{project}/merge_requests"), Some(&json!({"source_branch":branch,"target_branch":target,"title":format!("Revert \"{title}\""),"description":format!("This reverts merge request !{}",call.key.number),"remove_source_branch":true}))).await?;
        Ok::<(), GlError>(())
    }.await;
    guard.armed = false;
    if matches!(result, Err(GlError::Forge(_))) {
        return result;
    }
    if result.is_err() && removable {
        let cleanup = call
            .api
            .mutate(ForgeMethod::Delete, &guard.path, None)
            .await;
        if let Err(GlError::Forge(error)) = cleanup {
            return Err(GlError::Forge(error));
        }
    }
    result
}

/// Deletes the revert branch when the revert is dropped half way (`gitLabRevert.ts` onError).
struct BranchCleanup {
    api: super::api::GitLabApi,
    path: String,
    armed: bool,
}

impl Drop for BranchCleanup {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let api = self.api.clone();
            let path = std::mem::take(&mut self.path);
            runtime.spawn(async move {
                let _ = api.mutate(ForgeMethod::Delete, &path, None).await;
            });
        }
    }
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
        "update-branch" => {
            rebase(call, Duration::from_millis(250), Duration::from_secs(30)).await?
        }
        "merge" | "enable-auto-merge" => {
            if method == Some("rebase") {
                // gitlab.ts `validCommand` refuses the preliminary rebase for a merge action.
                return Err(GlError::Decode);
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

#[cfg(test)]
mod tests {
    use super::super::{GitLabBackend, api::GitLabApi, cli_auth::Glab, mapping::MrKey, testkit};
    use super::*;
    use crate::forge::credentials::{CredentialMetadata, CredentialSnapshot};
    use crate::secrets::SecretValue;

    #[tokio::test]
    async fn rebase_times_out_when_still_in_progress() {
        let fixture = testkit::Fixture::load("action-rebase-poll");
        let server = testkit::Server::start_fixture(&fixture).await;
        let backend = GitLabBackend::for_tests(Glab::from_path());
        let snapshot = CredentialSnapshot::external(
            CredentialMetadata {
                provider: "gitlab".into(),
                origin: server.origin.clone(),
                account: Some("alice".into()),
                secret_kind: None,
            },
            SecretValue::new(testkit::TOKEN),
        )
        .unwrap();
        let call = Call {
            api: GitLabApi::new(
                backend.shared.client(&server.origin).unwrap(),
                SecretValue::new(testkit::TOKEN),
                snapshot.identity().clone(),
            ),
            key: MrKey {
                host: server.host.clone(),
                repository: "team/repo".into(),
                number: 7,
            },
            cwd: "/replay/checkout".into(),
        };
        assert_eq!(
            rebase(&call, Duration::from_millis(1100), Duration::from_secs(1)).await,
            Err(GlError::Timeout)
        );
        assert_eq!(server.served(), 2);
    }
}
