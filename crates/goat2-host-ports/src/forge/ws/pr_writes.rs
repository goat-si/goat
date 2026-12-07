//! PR write dispatch, adapted from v1 apps/server/src/ws.ts:2564-2600.
use super::*;

pub struct PrWriteRequest {
    cwd: PathBuf,
    thread_id: Option<ThreadId>,
    pull_request: goat2_contracts::PullRequestRef,
    method: &'static str,
    input: Value,
}

#[allow(clippy::result_large_err)]
pub fn take_read(frame: ClientFrame, args: Value) -> Result<TakenRead, ClientFrame> {
    let (req_id, key, cwd, thread_id, pull_request, method, input) = match frame {
        ClientFrame::PullRequestReviewerCandidates {
            req_id,
            client_request_id,
            cwd,
            thread_id,
            pull_request,
            input,
            ..
        } => (
            req_id,
            client_request_id,
            cwd,
            thread_id,
            pull_request,
            "pull_request_reviewer_candidates",
            serde_json::to_value(input).expect("serializable input"),
        ),
        ClientFrame::PullRequestLabelCandidates {
            req_id,
            client_request_id,
            cwd,
            thread_id,
            pull_request,
            input,
            ..
        } => (
            req_id,
            client_request_id,
            cwd,
            thread_id,
            pull_request,
            "pull_request_label_candidates",
            serde_json::to_value(input).expect("serializable input"),
        ),
        ClientFrame::PullRequestBaseCandidates {
            req_id,
            client_request_id,
            cwd,
            thread_id,
            pull_request,
            input,
            ..
        } => (
            req_id,
            client_request_id,
            cwd,
            thread_id,
            pull_request,
            "pull_request_base_candidates",
            serde_json::to_value(input).expect("serializable input"),
        ),
        ClientFrame::PullRequestCapabilities {
            req_id,
            client_request_id,
            cwd,
            thread_id,
            pull_request,
            expected_account_id,
            ..
        } => (
            req_id,
            client_request_id,
            cwd,
            thread_id,
            pull_request,
            "pull_request_capabilities",
            serde_json::json!({"expectedAccountId":expected_account_id}),
        ),
        other => return Err(other),
    };
    Ok(TakenRead {
        req_id,
        key,
        args,
        request: ForgeReadRequest::PrWriteRead(PrWriteRequest {
            cwd: PathBuf::from(cwd.as_str()),
            thread_id,
            pull_request,
            method,
            input,
        }),
    })
}

#[allow(clippy::result_large_err)]
fn take_write(frame: ClientFrame) -> Result<PrWriteRequest, ClientFrame> {
    let (cwd, thread_id, pull_request, method, input) = match frame {
        ClientFrame::PullRequestRunAction {
            cwd,
            thread_id,
            pull_request,
            input,
            ..
        } => (
            cwd,
            thread_id,
            pull_request,
            "pull_request_run_action",
            serde_json::to_value(input).expect("serializable input"),
        ),
        ClientFrame::PullRequestUpdate {
            cwd,
            thread_id,
            pull_request,
            input,
            ..
        } => (
            cwd,
            thread_id,
            pull_request,
            "pull_request_update",
            serde_json::to_value(input).expect("serializable input"),
        ),
        ClientFrame::PullRequestComment {
            cwd,
            thread_id,
            pull_request,
            input,
            ..
        } => (
            cwd,
            thread_id,
            pull_request,
            "pull_request_comment",
            serde_json::to_value(input).expect("serializable input"),
        ),
        ClientFrame::PullRequestUpdateComment {
            cwd,
            thread_id,
            pull_request,
            input,
            ..
        } => (
            cwd,
            thread_id,
            pull_request,
            "pull_request_update_comment",
            serde_json::to_value(input).expect("serializable input"),
        ),
        ClientFrame::PullRequestSubmitReview {
            cwd,
            thread_id,
            pull_request,
            input,
            ..
        } => (
            cwd,
            thread_id,
            pull_request,
            "pull_request_submit_review",
            serde_json::to_value(input).expect("serializable input"),
        ),
        ClientFrame::PullRequestReplyThread {
            cwd,
            thread_id,
            pull_request,
            input,
            ..
        } => (
            cwd,
            thread_id,
            pull_request,
            "pull_request_reply_thread",
            serde_json::to_value(input).expect("serializable input"),
        ),
        ClientFrame::PullRequestSetThreadResolution {
            cwd,
            thread_id,
            pull_request,
            input,
            ..
        } => (
            cwd,
            thread_id,
            pull_request,
            "pull_request_set_thread_resolution",
            serde_json::to_value(input).expect("serializable input"),
        ),
        ClientFrame::PullRequestSetReaction {
            cwd,
            thread_id,
            pull_request,
            input,
            ..
        } => (
            cwd,
            thread_id,
            pull_request,
            "pull_request_set_reaction",
            serde_json::to_value(input).expect("serializable input"),
        ),
        ClientFrame::PullRequestSetFileViewed {
            cwd,
            thread_id,
            pull_request,
            input,
            ..
        } => (
            cwd,
            thread_id,
            pull_request,
            "pull_request_set_file_viewed",
            serde_json::to_value(input).expect("serializable input"),
        ),
        ClientFrame::PullRequestRequestReviewers {
            cwd,
            thread_id,
            pull_request,
            input,
            ..
        } => (
            cwd,
            thread_id,
            pull_request,
            "pull_request_request_reviewers",
            serde_json::to_value(input).expect("serializable input"),
        ),
        ClientFrame::PullRequestSetLabels {
            cwd,
            thread_id,
            pull_request,
            input,
            ..
        } => (
            cwd,
            thread_id,
            pull_request,
            "pull_request_set_labels",
            serde_json::to_value(input).expect("serializable input"),
        ),
        other => return Err(other),
    };
    Ok(PrWriteRequest {
        cwd: PathBuf::from(cwd.as_str()),
        thread_id,
        pull_request,
        method,
        input,
    })
}

pub async fn execute_write(
    host: &dyn WsHost,
    forge: &ForgeHost,
    frame: ClientFrame,
) -> Result<CommandValue, CommandError> {
    let request = take_write(frame)
        .map_err(|_| command_error(Reason::InvalidRequest, "not a pull request write"))?;
    execute(host, forge, request).await
}

pub async fn execute(
    host: &dyn WsHost,
    forge: &ForgeHost,
    request: PrWriteRequest,
) -> Result<CommandValue, CommandError> {
    let PrWriteRequest {
        cwd,
        thread_id,
        pull_request,
        method,
        input,
    } = request;
    validate_cwd_and_thread(host, cwd.clone(), thread_id.as_ref()).await?;
    if !forge.serves_forge() {
        return Err(map_forge_error(ForgeHostError::Disabled(
            "forge service is not configured on this host".into(),
        )));
    }
    let expected = input.get("expectedAccountId").and_then(Value::as_str);
    if method == "pull_request_capabilities" || expected.is_some() {
        let permissions = forge
            .pull_request_capabilities_for_account(cwd.clone(), pull_request.clone(), expected)
            .await
            .map_err(map_forge_error)?;
        if method == "pull_request_capabilities" {
            return Ok(CommandValue {
                pull_request_capabilities: Some(Box::new(permissions)),
                ..Default::default()
            });
        }
    }
    let result = match method {
        "pull_request_run_action" => {
            forge
                .pull_request_run_action(cwd, pull_request, input)
                .await
        }
        "pull_request_update" => forge.pull_request_update(cwd, pull_request, input).await,
        "pull_request_comment" => forge.pull_request_comment(cwd, pull_request, input).await,
        "pull_request_update_comment" => {
            forge
                .pull_request_update_comment(cwd, pull_request, input)
                .await
        }
        "pull_request_submit_review" => {
            forge
                .pull_request_submit_review(cwd, pull_request, input)
                .await
        }
        "pull_request_reply_thread" => {
            forge
                .pull_request_reply_thread(cwd, pull_request, input)
                .await
        }
        "pull_request_set_thread_resolution" => {
            forge
                .pull_request_set_thread_resolution(cwd, pull_request, input)
                .await
        }
        "pull_request_set_reaction" => {
            forge
                .pull_request_set_reaction(cwd, pull_request, input)
                .await
        }
        "pull_request_set_file_viewed" => {
            forge
                .pull_request_set_file_viewed(cwd, pull_request, input)
                .await
        }
        "pull_request_request_reviewers" => {
            forge
                .pull_request_request_reviewers(cwd, pull_request, input)
                .await
        }
        "pull_request_set_labels" => {
            forge
                .pull_request_set_labels(cwd, pull_request, input)
                .await
        }
        "pull_request_reviewer_candidates" => {
            forge
                .pull_request_reviewer_candidates(cwd, pull_request, input)
                .await
        }
        "pull_request_label_candidates" => {
            forge
                .pull_request_label_candidates(cwd, pull_request, input)
                .await
        }
        "pull_request_base_candidates" => {
            forge
                .pull_request_base_candidates(cwd, pull_request, input)
                .await
        }
        _ => {
            return Err(command_error(
                Reason::InvalidRequest,
                "invalid pull request method",
            ));
        }
    }
    .map_err(|error| {
        if ForgeHost::is_pull_request_write_outcome_unknown(&error) {
            let mut result = command_error(
                Reason::UnknownOutcome,
                "The change may have been applied. Check the pull request before trying again.",
            );
            result.retryable = false;
            result
        } else {
            map_forge_error(error)
        }
    })?;
    let mut value = CommandValue::default();
    match method {
        "pull_request_run_action" => {
            value.pull_request_action =
                Some(Box::new(serde_json::from_value(result).map_err(|_| {
                    command_error(Reason::Internal, "Invalid PR action response")
                })?))
        }
        "pull_request_reviewer_candidates" => {
            value.pull_request_reviewer_candidates =
                Some(Box::new(serde_json::from_value(result).map_err(|_| {
                    command_error(Reason::Internal, "Invalid reviewer candidates response")
                })?))
        }
        "pull_request_label_candidates" => {
            value.pull_request_label_candidates =
                Some(Box::new(serde_json::from_value(result).map_err(|_| {
                    command_error(Reason::Internal, "Invalid label candidates response")
                })?))
        }
        "pull_request_base_candidates" => {
            value.pull_request_base_candidates = Some(
                serde_json::from_value(result.get("candidates").cloned().ok_or_else(|| {
                    command_error(Reason::Internal, "Invalid base candidates response")
                })?)
                .map_err(|_| command_error(Reason::Internal, "Invalid base candidates response"))?,
            );
        }
        _ => {}
    }
    Ok(value)
}
