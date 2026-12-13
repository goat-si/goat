//! One stack edge, one pinned credential, one provider mutation. Never forward stackNumber.
use super::*;
use goat2_contracts::{PullRequestMcpAction as Action, PullRequestStackAction, PullRequestState};
use serde_json::json;

impl ForgeHost {
    pub async fn pull_request_stack_action(
        &self,
        cwd: PathBuf,
        child: goat2_contracts::PullRequestRef,
        input: Value,
    ) -> Result<Value, ForgeHostError> {
        let denied = || ForgeHostError::Precondition(OPERATION_NOT_PERMITTED.into());
        let stack = serde_json::from_value::<PullRequestStackAction>(input.clone())
            .ok()
            .filter(|s| s.valid_for(child.number))
            .ok_or_else(|| ForgeHostError::InvalidRequest("Invalid stack arguments.".into()))?;
        let (service, child, source, snapshot) = self.pr_write_context(cwd, child).await?;
        if child.host != "github.com" || snapshot.identity().provider() != "github" {
            return Err(denied());
        }
        let parent = PullRequestRef {
            number: stack.parent_number,
            ..child.clone()
        };
        for request in [&child, &parent] {
            let is_child = request == &child;
            let raw = service
                .dispatch_pr_write(request, &snapshot, "pr.capabilities", &json!({}))
                .await?;
            let permissions: PullRequestPermissionsResult =
                serde_json::from_value(raw).map_err(|_| denied())?;
            let caps = &permissions.capabilities;
            let viewer = &permissions.viewer_permissions;
            if caps.stacks != Some(true)
                || caps.stack_actions != Some(true)
                || !viewer.actions.iter().any(|v| v == "merge")
                || permissions.auto_merge_enabled == Some(true)
            {
                return Err(denied());
            }
            let detail = match service
                .read_fresh_scoped(
                    request.clone(),
                    ExecutionContext {
                        execution: LOCAL_EXECUTION_CONTEXT.into(),
                        operation: ForgeOperation::PullRequestDetail,
                    },
                    source.clone(),
                )
                .await?
            {
                ForgeRead::Detail(d) => d,
                ForgeRead::DetailWithAssignees(d) => d.detail,
                _ => return Err(denied()),
            };
            let (branch, sha) = if is_child {
                (&stack.head_ref_name, &stack.head_sha)
            } else {
                (&stack.parent_ref_name, &stack.parent_head_sha)
            };
            let pr = &detail.summary;
            if pr.host != request.host
                || !pr.repository.eq_ignore_ascii_case(&request.repository)
                || pr.number != request.number
                || pr.state != PullRequestState::Open
                || pr.is_draft
                || pr.head_branch != *branch
                || pr.base_branch.is_empty()
                || pr.base_branch == stack.head_ref_name
                || (!is_child && pr.base_branch == stack.parent_ref_name)
                || (is_child && pr.base_branch != stack.expected_base_ref_name)
            {
                return Err(ForgeHostError::Precondition(
                    "The stack relationship changed or is unavailable.".into(),
                ));
            }
            if !detail
                .head_sha
                .as_ref()
                .is_some_and(|h| h.eq_ignore_ascii_case(sha))
            {
                return Err(ForgeHostError::Precondition(HEAD_CHANGED.into()));
            }
            if is_child {
                let (method, args) = match stack.action {
                    Action::Restack => (
                        "pr.run_action",
                        json!({"action":"update-branch","updateMethod":"merge"}),
                    ),
                    Action::Fold => (
                        "pr.run_action",
                        json!({"action":"merge","headSha":sha,"mergeMethod":"squash"}),
                    ),
                    Action::Retarget => ("pr.update", json!({"baseRefName":stack.parent_ref_name})),
                    _ => return Err(denied()),
                };
                let merge = detail.merge_capabilities.map(Into::into);
                authorize(method, &args, caps, viewer, merge.as_ref())?;
                if stack.action == Action::Retarget {
                    let candidates = service
                        .dispatch_pr_write(request, &snapshot, "pr.base_candidates", &json!({}))
                        .await?;
                    if !valid_response("pr.base_candidates", &candidates, request)
                        || !candidates["candidates"]
                            .as_array()
                            .is_some_and(|names| names.iter().any(|s| s == &stack.parent_ref_name))
                    {
                        return Err(denied());
                    }
                }
            }
            if stack.action == Action::Fold {
                let hold = service
                    .dispatch_pr_write(request, &snapshot, "pr.merge_hold", &json!({}))
                    .await?;
                if hold != json!({"reason":null}) {
                    return Err(ForgeHostError::Precondition(
                        "A stack layer is on hold or its hold could not be checked.".into(),
                    ));
                }
            }
        }
        let fresh = source.snapshot().await.map_err(|_| denied())?;
        if fresh.identity() != snapshot.identity() {
            return Err(denied());
        }
        let _child = InvalidateAfterDispatch {
            host: self,
            request: &child,
        };
        let _parent = InvalidateAfterDispatch {
            host: self,
            request: &parent,
        };
        match service
            .dispatch_pr_write(&child, &snapshot, "pr.stack_action", &input)
            .await
        {
            Ok(value) if value == json!({}) => Ok(value),
            Err(ForgeError::WritePrecondition) => Err(ForgeHostError::Precondition(
                "GitHub could not confirm a safe stack change. Read both pull requests again."
                    .into(),
            )),
            _ => Err(ForgeHostError::Failed(WRITE_OUTCOME_UNKNOWN.into())),
        }
    }
}
