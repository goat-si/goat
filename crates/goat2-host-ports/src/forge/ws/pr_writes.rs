//! PR write dispatch, adapted from v1 apps/server/src/ws.ts:2564-2600.
use super::*;

pub struct PrWriteRequest {
    cwd: PathBuf,
    thread_id: Option<ThreadId>,
    pull_request: goat2_contracts::PullRequestRef,
    method: &'static str,
    input: Value,
}

fn issue_request(input: Box<goat2_contracts::IssueWriteInput>) -> (&'static str, Value) {
    use goat2_contracts::IssueWriteInput;
    let method = match &*input {
        IssueWriteInput::Capabilities => "issue.capabilities",
        IssueWriteInput::Candidates { .. } => "issue.candidates",
        IssueWriteInput::Create { .. } => "issue.create",
        IssueWriteInput::Comment { .. } => "issue.comment",
        IssueWriteInput::Update { .. } => "issue.update",
        IssueWriteInput::State { .. } => "issue.state",
    };
    let mut value = serde_json::to_value(input).expect("serializable issue input");
    if let Some(map) = value.as_object_mut() {
        map.remove("kind");
    }
    (method, value)
}

#[allow(clippy::result_large_err)]
pub fn take_read(frame: ClientFrame, args: Value) -> Result<TakenRead, ClientFrame> {
    let (req_id, key, cwd, thread_id, pull_request, method, input) = match frame {
        ClientFrame::IssueWrite {
            req_id,
            client_request_id,
            cwd,
            thread_id,
            issue,
            input,
            expected_account_id,
            ..
        } if !input.is_mutation() => {
            let (method, mut input) = issue_request(input);
            if let Some(account) = expected_account_id {
                input["expectedAccountId"] = Value::String(account);
            }
            (
                req_id,
                client_request_id,
                cwd,
                thread_id,
                issue.into(),
                method,
                input,
            )
        }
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
        ClientFrame::PullRequestAssigneeCandidates {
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
            "pull_request_assignee_candidates",
            serde_json::to_value(input).expect("serializable input"),
        ),
        ClientFrame::PullRequestMilestoneCandidates {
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
            "pull_request_milestone_candidates",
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
        ClientFrame::IssueWrite {
            cwd,
            thread_id,
            issue,
            input,
            expected_account_id,
            ..
        } if input.is_mutation() => {
            let (method, mut input) = issue_request(input);
            if let Some(account) = expected_account_id {
                input["expectedAccountId"] = Value::String(account);
            }
            (cwd, thread_id, issue.into(), method, input)
        }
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
        ClientFrame::PullRequestSetAssignees {
            cwd,
            thread_id,
            pull_request,
            input,
            ..
        } => (
            cwd,
            thread_id,
            pull_request,
            "pull_request_set_assignees",
            serde_json::to_value(input).expect("serializable input"),
        ),
        ClientFrame::PullRequestSetMilestone {
            cwd,
            thread_id,
            pull_request,
            input,
            ..
        } => (
            cwd,
            thread_id,
            pull_request,
            "pull_request_set_milestone",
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
    if method.starts_with("issue.") {
        let result = forge
            .issue_write(cwd, pull_request, method, input)
            .await
            .map_err(|error| {
                if ForgeHost::is_pull_request_write_outcome_unknown(&error) {
                    let mut result = command_error(
                        Reason::UnknownOutcome,
                        "The issue may have changed. Check it before trying again.",
                    );
                    result.retryable = false;
                    result
                } else {
                    map_forge_error(error)
                }
            })?;
        let kind = match method {
            "issue.capabilities" => "capabilities",
            "issue.candidates" => "candidates",
            "issue.create" => "created",
            _ => "applied",
        };
        let mut object = result
            .as_object()
            .cloned()
            .ok_or_else(|| command_error(Reason::Internal, "Invalid issue response"))?;
        object.insert("kind".into(), Value::String(kind.into()));
        let receipt = serde_json::from_value(Value::Object(object))
            .map_err(|_| command_error(Reason::Internal, "Invalid issue response"))?;
        return Ok(CommandValue {
            issue_write: Some(Box::new(receipt)),
            ..Default::default()
        });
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
        "pull_request_assignee_candidates" => {
            forge
                .pull_request_assignee_candidates(cwd, pull_request, input)
                .await
        }
        "pull_request_set_assignees" => {
            forge
                .pull_request_set_assignees(cwd, pull_request, input)
                .await
        }
        "pull_request_milestone_candidates" => {
            forge
                .pull_request_milestone_candidates(cwd, pull_request, input)
                .await
        }
        "pull_request_set_milestone" => {
            forge
                .pull_request_set_milestone(cwd, pull_request, input)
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
        if matches!(error, ForgeHostError::PartialRerunUnknown { .. }) {
            map_forge_error(error)
        } else if ForgeHost::is_pull_request_write_outcome_unknown(&error) {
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
        "pull_request_assignee_candidates" => {
            value.pull_request_assignee_candidates =
                Some(Box::new(serde_json::from_value(result).map_err(|_| {
                    command_error(Reason::Internal, "Invalid assignee candidates response")
                })?))
        }
        "pull_request_milestone_candidates" => {
            value.pull_request_milestone_candidates =
                Some(Box::new(serde_json::from_value(result).map_err(|_| {
                    command_error(Reason::Internal, "Invalid milestone candidates response")
                })?))
        }
        _ => {}
    }
    Ok(value)
}

#[cfg(test)]
mod assignee_routing_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn issue_reads_and_mutations_take_separate_paths() {
        let base = json!({"type":"issue_write","reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"t","issue":{"host":"github.com","repository":"a/b","number":1},"input":{"kind":"capabilities"}});
        let read: ClientFrame = serde_json::from_value(base.clone()).unwrap();
        assert!(take_read(read.clone(), json!({})).is_ok());
        assert!(take_write(read).is_err());
        let mut mutation = base;
        mutation["input"] = json!({"kind":"comment","body":"hello"});
        mutation["expectedAccountId"] = json!("viewer-1");
        let write: ClientFrame = serde_json::from_value(mutation).unwrap();
        assert!(take_read(write.clone(), json!({})).is_err());
        assert!(take_write(write).is_ok());
    }

    #[test]
    fn milestone_read_and_write_route_to_forge() {
        let frame = |kind, input| -> ClientFrame {
            serde_json::from_value(json!({"type":kind,"reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"t","pullRequest":{"host":"github.com","repository":"a/b","number":1},"input":input})).unwrap()
        };
        let read = frame("pull_request_milestone_candidates", json!({}));
        let taken = take_read(read, json!({})).expect("candidate read routed");
        let ForgeReadRequest::PrWriteRead(request) = taken.request else {
            panic!("wrong read route")
        };
        assert_eq!(request.method, "pull_request_milestone_candidates");
        let write = frame("pull_request_set_milestone", json!({"milestone":null}));
        let request = take_write(write).expect("milestone write routed");
        assert_eq!(request.method, "pull_request_set_milestone");
        assert_eq!(request.input, json!({"milestone":null}));
    }

    #[test]
    fn candidates_are_reads_and_assignments_are_writes() {
        let frame = |kind, input| -> ClientFrame {
            serde_json::from_value(json!({"type":kind,"reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"t","pullRequest":{"host":"github.com","repository":"a/b","number":1},"input":input})).unwrap()
        };
        let read = frame("pull_request_assignee_candidates", json!({"query":"ali"}));
        let taken = take_read(read.clone(), json!({})).ok().unwrap();
        let ForgeReadRequest::PrWriteRead(request) = taken.request else {
            panic!("expected PR read")
        };
        assert_eq!(request.method, "pull_request_assignee_candidates");
        assert_eq!(request.input, json!({"query":"ali"}));
        assert!(take_write(read).is_err());

        let write = frame(
            "pull_request_set_assignees",
            json!({"assignees":["alice"],"assigned":false}),
        );
        assert!(take_read(write.clone(), json!({})).is_err());
        let request = take_write(write).ok().unwrap();
        assert_eq!(request.method, "pull_request_set_assignees");
        assert_eq!(
            request.input,
            json!({"assignees":["alice"],"assigned":false})
        );
    }
}
