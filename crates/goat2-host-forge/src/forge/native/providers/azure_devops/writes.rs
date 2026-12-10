//! Azure DevOps pull request writes (`apps/forge-helper/src/drivers/azure-devops-writes.ts`): each is one
//! repository-scoped REST call, never retried, never redirected. Head-bound writes first read both
//! of Azure's names for the head and proceed only when both equal the commit the viewer saw.

use serde_json::{Map, Value, json};

use super::super::super::ForgeMethod;
use super::super::v1_wire::schema::int;
use super::super::v1_wire::{Admitted, HttpPool, js_trim};
use super::json::{self, Viewer};
use super::repo_ref::{RepoRef, encode_segment};
use super::rest::{Call, Rest, RestError, Route};
use crate::forge::ForgeError;

pub(super) const ACTIONS: [&str; 5] = ["merge", "close", "reopen", "ready", "draft"];
const MERGE_METHODS: [&str; 2] = ["merge", "squash"];
const VERDICTS: [&str; 3] = ["comment", "approve", "request-changes"];

/// What this adapter can write. Azure states no per-user permission cheaply; its 403 is final.
pub(super) fn write_capabilities() -> Value {
    json!({
        "diff": true, "comment": true, "actions": ACTIONS, "mergeMethods": MERGE_METHODS,
        "expectedHeadMergeMethods": MERGE_METHODS, "search": false, "reactions": false,
        "viewedFiles": "environment",
        "review": {"inlineComment": false, "reply": false, "resolve": false, "verdicts": VERDICTS},
        "reviewers": {"request": false, "listCandidates": false},
        "edit": {"changeRequest": true, "comment": false},
    })
}

pub(super) fn viewer_permissions() -> Map<String, Value> {
    let permissions = json!({
        "actions": ACTIONS, "comment": true, "resolve": false, "verdicts": VERDICTS,
        "requestReviewers": false, "labels": false, "editChangeRequest": true, "maintainerEdits": false,
    });
    permissions.as_object().cloned().unwrap_or_default()
}

/// The write path's failure mapping (`azure-devops-writes.ts` `failure`).
fn failure(error: RestError) -> ForgeError {
    match error {
        RestError::Fenced(error) => error,
        RestError::RateLimited(retry_at) => ForgeError::RateLimited { retry_at },
        RestError::Unauthenticated => ForgeError::Unavailable,
        RestError::NotFound => ForgeError::NotFound,
        _ => ForgeError::Transport,
    }
}

pub(super) struct Target<'a> {
    pub http: &'a HttpPool,
    pub rest: &'a Rest,
    pub repo: &'a RepoRef,
    pub credential: &'a Admitted,
}

/// `/^[0-9a-f]{40}(?:[0-9a-f]{24})?$/i`.
fn full_commit(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Target<'_> {
    async fn call(&self, call: Call<'_>) -> Result<Value, ForgeError> {
        let body = self
            .rest
            .request(self.http, self.repo, self.credential, call)
            .await
            .map_err(failure)?;
        if body.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&body).map_err(|_| ForgeError::Transport)
    }

    fn pull_request_path(&self, number: i64) -> String {
        format!(
            "/_apis/git/repositories/{}/pullRequests/{number}",
            encode_segment(&self.repo.repository)
        )
    }

    /// `azureViewer`.
    pub(super) async fn viewer(&self) -> Result<Viewer, ForgeError> {
        let raw = self.call(Call::get(Route::ConnectionData)).await?;
        json::connection_data(&raw).ok_or(ForgeError::Unavailable)
    }

    async fn write(
        &self,
        number: i64,
        suffix: &str,
        method: ForgeMethod,
        body: Value,
    ) -> Result<Value, ForgeError> {
        let path = format!("{}{suffix}", self.pull_request_path(number));
        self.call(Call {
            route: Route::Project(&path),
            query: Vec::new(),
            method,
            body: Some(serde_json::to_vec(&body).map_err(|_| ForgeError::Transport)?),
            zip: false,
            preview: false,
            mutation: true,
        })
        .await
    }

    /// `current`: the status and both heads (latest pushed iteration, lastMergeSourceCommit).
    async fn current(&self, number: i64) -> Result<(String, [String; 2]), ForgeError> {
        let path = self.pull_request_path(number);
        let raw = self.call(Call::get(Route::Project(&path))).await?;
        let merge = raw
            .pointer("/lastMergeSourceCommit/commitId")
            .and_then(Value::as_str)
            .filter(|commit| full_commit(commit));
        let status = raw.get("status").and_then(Value::as_str);
        let (Some(merge), Some(status)) = (merge, status) else {
            return Err(ForgeError::Transport);
        };
        if raw.get("pullRequestId").and_then(int) != Some(number) {
            return Err(ForgeError::Transport);
        }
        let iterations_path = format!("{path}/iterations");
        let iterations = self
            .call(Call::get(Route::Project(&iterations_path)))
            .await?;
        let mut rows: Vec<(i64, &Value)> = iterations
            .get("value")
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .filter_map(|row| Some((row.get("id").and_then(int)?, row)))
                    .collect()
            })
            .unwrap_or_default();
        rows.sort_by_key(|(id, _)| *id);
        let latest = rows
            .last()
            .and_then(|(_, row)| row.pointer("/sourceRefCommit/commitId"))
            .and_then(Value::as_str)
            .filter(|commit| full_commit(commit))
            .ok_or(ForgeError::Transport)?;
        Ok((
            status.to_lowercase(),
            [latest.to_lowercase(), merge.to_lowercase()],
        ))
    }
}

/// Exact, full commits only: a prefix could name a commit pushed after the viewer looked.
fn same_head(expected: Option<&Value>, heads: &[String; 2]) -> bool {
    expected
        .and_then(Value::as_str)
        .filter(|expected| full_commit(expected))
        .is_some_and(|expected| heads.iter().all(|head| *head == expected.to_lowercase()))
}

fn comment_thread(body: &Value) -> Value {
    json!({"comments": [{"parentCommentId": 0, "content": body, "commentType": 1}], "status": "active"})
}

/// `azureDirectWrite`: `Ok(None)` for the methods answered elsewhere (capabilities, merge hold).
pub(super) async fn direct_write(
    target: &Target<'_>,
    method: &str,
    number: i64,
    input: &Value,
) -> Result<Option<Value>, ForgeError> {
    match method {
        "pr.capabilities" | "pr.merge_hold" => Ok(None),
        "pr.routing_identity" => {
            let viewer = target.viewer().await?;
            Ok(Some(
                json!({"accountId": viewer.id, "viewer": viewer.login}),
            ))
        }
        "pr.comment" => {
            let body = input.get("body").cloned().unwrap_or(Value::Null);
            target
                .write(number, "/threads", ForgeMethod::Post, comment_thread(&body))
                .await?;
            Ok(Some(json!({})))
        }
        "pr.update" => {
            let mut body = Map::new();
            if let Some(title) = input.get("title") {
                body.insert("title".into(), title.clone());
            }
            if let Some(description) = input.get("body") {
                body.insert("description".into(), description.clone());
            }
            if body.is_empty() || input.get("maintainerCanModify").is_some() {
                return Err(ForgeError::Unavailable);
            }
            target
                .write(number, "", ForgeMethod::Patch, Value::Object(body))
                .await?;
            Ok(Some(json!({})))
        }
        "pr.submit_review" => submit_review(target, number, input).await.map(Some),
        "pr.run_action" => run_action(target, number, input).await.map(Some),
        _ => Err(ForgeError::Unavailable),
    }
}

async fn submit_review(
    target: &Target<'_>,
    number: i64,
    input: &Value,
) -> Result<Value, ForgeError> {
    let body = input
        .get("body")
        .and_then(Value::as_str)
        .filter(|body| !js_trim(body).is_empty());
    let has_comments = input
        .get("comments")
        .and_then(Value::as_array)
        .is_some_and(|comments| !comments.is_empty());
    if has_comments || input.get("revision").is_some() {
        return Err(ForgeError::WritePrecondition);
    }
    let vote = match input.get("verdict").and_then(Value::as_str) {
        Some("approve") => Some(10),
        Some("request-changes") => Some(-5),
        _ => None,
    };
    // Azure has no single call for a vote with a message: only one of the two is accepted.
    if vote.is_none() == body.is_none() {
        return Err(ForgeError::WritePrecondition);
    }
    // Resolve the viewer and check the head before the write, so a refusal leaves nothing behind.
    let viewer = match vote {
        Some(_) => Some(target.viewer().await?),
        None => None,
    };
    if input.get("expectedHeadSha").is_some() {
        let (_, heads) = target.current(number).await?;
        if !same_head(input.get("expectedHeadSha"), &heads) {
            return Err(ForgeError::WritePrecondition);
        }
    }
    if let Some(body) = body {
        target
            .write(
                number,
                "/threads",
                ForgeMethod::Post,
                comment_thread(&json!(body)),
            )
            .await?;
    } else if let (Some(viewer), Some(vote)) = (viewer, vote) {
        let suffix = format!("/reviewers/{}", encode_segment(&viewer.id));
        target
            .write(number, &suffix, ForgeMethod::Put, json!({"vote": vote}))
            .await?;
    }
    Ok(json!({}))
}

async fn run_action(target: &Target<'_>, number: i64, input: &Value) -> Result<Value, ForgeError> {
    let action = input.get("action").and_then(Value::as_str);
    if action == Some("merge") {
        let strategy = match input.get("mergeMethod").and_then(Value::as_str) {
            Some("squash") => "squash",
            Some("merge") => "noFastForward",
            _ => return Err(ForgeError::WritePrecondition),
        };
        let Some(head) = input
            .get("headSha")
            .and_then(Value::as_str)
            .filter(|head| full_commit(head))
        else {
            return Err(ForgeError::WritePrecondition);
        };
        // Complete with the exact source commit the viewer saw; both of Azure's heads must still be it.
        let (status, heads) = target.current(number).await?;
        if status != "active" || !same_head(input.get("headSha"), &heads) {
            return Err(ForgeError::WritePrecondition);
        }
        let body = json!({
            "status": "completed",
            "lastMergeSourceCommit": {"commitId": head.to_lowercase()},
            "completionOptions": {"mergeStrategy": strategy},
        });
        target.write(number, "", ForgeMethod::Patch, body).await?;
        return Ok(json!({}));
    }
    let patch = match action {
        Some("close") => json!({"status": "abandoned"}),
        Some("reopen") => json!({"status": "active"}),
        Some("ready") => json!({"isDraft": false}),
        Some("draft") => json!({"isDraft": true}),
        _ => return Err(ForgeError::Unavailable),
    };
    if input.get("headSha").is_some() {
        return Err(ForgeError::Unavailable);
    }
    target.write(number, "", ForgeMethod::Patch, patch).await?;
    Ok(json!({}))
}
