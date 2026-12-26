//! Human approval for `project.delete`: approval scopes and grant request ids, the standing of an
//! earlier approval, and the approval request itself.

use std::collections::HashSet;

use goat2_contracts::{
    ApprovalDecision, ApprovalOption, ItemId, LogEvent, Project, ProjectId, ProviderRequestKind,
    RequestId, RequestKind, RequestOpened, RequestOrigin, RequestOutcome, RunId, ThreadId,
    TurnItem, TurnItemBody, TurnItemStatus, limits::NEEDS_YOU_SUMMARY_MAX_CHARS, text::clamp_chars,
};

use crate::api::{Caller, ErrorCode, Handoff, NextCall, SurfaceResult};
use crate::core::Host;

// ------------------------------------------------------------------ 4. project.delete

pub(super) const PROJECT_DELETE_GRANT_PREFIX: &str = "grant_";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum DeleteApprovalStanding {
    Allowed,
    Declined,
    Pending(RequestId),
    Ask(RequestId),
}

pub(super) fn project_delete_approval_scope(
    client_request_id: &str,
    project_id: &ProjectId,
    force: bool,
    active_code_cell: Option<&crate::api::ActiveCodeCellCall>,
) -> String {
    let mut scope = format!("project.delete:{client_request_id}:{project_id}:force={force}");
    if let Some(ctx) = active_code_cell {
        scope.push_str(&format!(
            ":codecell:{}:{}:{}",
            ctx.lineage_id, ctx.step_index, ctx.fingerprint
        ));
    }
    scope
}

pub(super) fn project_delete_request_id(thread: &ThreadId, run: &RunId, scope: &str) -> RequestId {
    RequestId::new(format!(
        "{PROJECT_DELETE_GRANT_PREFIX}{}",
        crate::util::stable_id(&[thread.as_str(), "grant", scope, run.as_str()])
    ))
}

pub(super) fn grant_attempt_of(base: &RequestId, id: &RequestId) -> Option<u32> {
    let rest = id.as_str().strip_prefix(base.as_str())?;
    if rest.is_empty() {
        Some(0)
    } else {
        let digits = rest.strip_prefix('_')?;
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        digits.parse::<u32>().ok().filter(|&n| n > 0)
    }
}

pub(super) fn grant_attempt_id(base: &RequestId, attempt: u32) -> RequestId {
    if attempt == 0 {
        base.clone()
    } else {
        RequestId::new(format!("{base}_{attempt}"))
    }
}

pub(super) fn delete_approval_standing_in(
    events: &[&LogEvent],
    thread: &ThreadId,
    run: &RunId,
    scope: &str,
) -> DeleteApprovalStanding {
    let base = project_delete_request_id(thread, run, scope);
    let mut open_ids: HashSet<RequestId> = HashSet::new();
    let mut resolved_ids: HashSet<RequestId> = HashSet::new();
    let mut latest: Option<(u32, DeleteApprovalStanding)> = None;

    for event in events {
        match event {
            LogEvent::RequestOpened(opened)
                if opened.origin == Some(RequestOrigin::Engine)
                    && opened.kind == RequestKind::Approval
                    && crate::grants::is_grant_request(&opened.request_id) =>
            {
                if resolved_ids.contains(&opened.request_id) {
                    continue;
                }
                if let Some(n) = grant_attempt_of(&base, &opened.request_id) {
                    open_ids.insert(opened.request_id.clone());
                    if latest.as_ref().is_none_or(|(m, _)| n > *m) {
                        latest = Some((
                            n,
                            DeleteApprovalStanding::Pending(opened.request_id.clone()),
                        ));
                    }
                }
            }
            LogEvent::RequestResolved(resolved) => {
                if !open_ids.remove(&resolved.request_id) {
                    continue;
                }
                resolved_ids.insert(resolved.request_id.clone());
                if let Some(n) = grant_attempt_of(&base, &resolved.request_id)
                    && latest.as_ref().is_some_and(|(m, _)| *m == n)
                {
                    // Strictly single-call confirmation: only explicit `Accept` approves this
                    // exact call; `AcceptForSession` is never offered and never accepted.
                    let state = match resolved.outcome {
                        RequestOutcome::Accept => DeleteApprovalStanding::Allowed,
                        RequestOutcome::Decline => DeleteApprovalStanding::Declined,
                        RequestOutcome::AcceptForSession if scope.starts_with("thread.delete") => {
                            DeleteApprovalStanding::Declined
                        }
                        _ => DeleteApprovalStanding::Ask(grant_attempt_id(
                            &base,
                            n.saturating_add(1),
                        )),
                    };
                    latest = Some((n, state));
                }
            }
            _ => {}
        }
    }

    match latest {
        Some((_, state)) => state,
        None => DeleteApprovalStanding::Ask(base),
    }
}

pub(crate) fn caller_live_for_approval(host: &Host, caller: &Caller) -> bool {
    !host.is_shutting_down()
        && host.runtime_of(&caller.thread_id).is_some_and(|rt| {
            rt.active_run.as_ref() == Some(&caller.run_id)
                && rt.process_generation == caller.process_generation
                && !rt.stopping
                && rt.fenced.is_none()
        })
}

/// Require an explicit single-call person-only approval card on the caller's thread before
/// `project.delete` executes, regardless of runtime mode (including `RuntimeMode::FullAccess`).
// discipline-allow: suppression-reason moved unchanged from goat2-host-core mcp/part5_ops.rs
#[allow(clippy::result_large_err)]
pub(super) async fn ensure_project_delete_human_approval(
    host: &Host,
    caller: &Caller,
    project: &Project,
    force: bool,
    idle_thread_count: usize,
    client_request_id: &str,
) -> Result<(), SurfaceResult> {
    let active_code_cell = super::super::code_run::current_active_code_cell();
    let scope = project_delete_approval_scope(
        client_request_id,
        &project.id,
        force,
        active_code_cell.as_ref(),
    );
    let summary = clamp_chars(
        &format!("Delete project '{}'?", project.title.as_str()),
        NEEDS_YOU_SUMMARY_MAX_CHARS,
    );
    let thread_clause = if force && idle_thread_count > 0 {
        format!(
            "This has force:true and will also delete {idle_thread_count} idle non-bot thread(s). "
        )
    } else {
        String::new()
    };
    let reason = goat2_host_ports::core::redaction::approval_card_text(
        host.approval_values(),
        &format!(
            "The agent wants to soft-delete project '{}' ({}, workspace '{}') via project.delete (clientRequestId '{}').",
            project.title.as_str(),
            project.id,
            project.workspace_root.as_str(),
            client_request_id,
        ),
        &format!(
            "{thread_clause}Approve: this exact single delete call only. Decline: refuse this delete."
        ),
    );
    let handoff_title = format!(
        "Deleting project '{}' ({}) always requires a person's explicit single-call approval. GOAT asked them on the needs-you card; call again once they answer.",
        project.title.as_str(),
        project.id,
    );

    ensure_delete_human_approval(
        host,
        caller,
        scope,
        summary,
        reason,
        handoff_title,
        "project.delete",
    )
    .await
}

#[allow(clippy::result_large_err)] // reason: the shared MCP refusal type is returned by value
pub(crate) async fn ensure_delete_human_approval(
    host: &Host,
    caller: &Caller,
    scope: String,
    summary: String,
    reason: String,
    handoff_title: String,
    path: &'static str,
) -> Result<(), SurfaceResult> {
    let active_code_cell = super::super::code_run::current_active_code_cell();
    let _fenced = host.fence_lock(&caller.thread_id).lock_owned().await;
    if !caller_live_for_approval(host, caller) {
        return Err(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "no_active_run",
            "the calling run has ended, so nothing was written",
            false,
        ));
    }

    let cloned_host = host.clone();
    let thread = caller.thread_id.clone();
    let run = caller.run_id.clone();
    let summary_for_task = summary.clone();
    let reason_for_task = reason.clone();
    let standing = tokio::task::spawn_blocking(move || {
        let lines = cloned_host.store().read_after(&thread, 0).map_err(|_| ())?;
        let events: Vec<&LogEvent> = lines.iter().map(|l| &l.event).collect();
        let standing = delete_approval_standing_in(&events, &thread, &run, &scope);
        let DeleteApprovalStanding::Ask(id) = standing else {
            return Ok(standing);
        };
        let code_cell_approval = active_code_cell
            .as_ref()
            .map(|ctx| Box::new(cloned_host.code_cell_approval_for_request(&thread, &id, ctx)));
        let options = vec![
            ApprovalOption {
                decision: ApprovalDecision::Accept,
                label: "Approve".to_owned(),
                warning: None,
            },
            ApprovalOption {
                decision: ApprovalDecision::Decline,
                label: "Decline".to_owned(),
                warning: None,
            },
        ];
        let now = crate::util::now_rfc3339();
        let item = TurnItem {
            id: ItemId::new(id.to_string()),
            thread_id: thread.clone(),
            run_id: Some(run.clone()),
            provider_thread_id: None,
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 0,
            status: TurnItemStatus::Waiting,
            title: Some(summary_for_task.clone()),
            started_at: Some(now.clone()),
            completed_at: None,
            updated_at: now,
            body: TurnItemBody::ApprovalRequest {
                request_id: id.clone(),
                request_kind: ProviderRequestKind::Permission,
                prompt: Some(summary_for_task.clone()),
                reason: Some(reason_for_task.clone()),
                options: Some(options),
                exact: false,
            },
        };
        let opened = RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            opened_at: None,
            computer_use_app: None,
            request_id: id.clone(),
            run_id: Some(run.clone()),
            item_id: None,
            kind: RequestKind::Approval,
            summary: summary_for_task,
            context: Some(reason_for_task),
            options: None,
            recommended: None,
            item: Some(Box::new(item)),
            origin: Some(RequestOrigin::Engine),
            expires_at: None,
            secret: None,
            handoff: None,
            code_cell_approval,
        };
        cloned_host
            .append(&thread, vec![LogEvent::RequestOpened(opened)])
            .map_err(|e| {
                tracing::warn!(
                    target: "goat2_host::mcp",
                    "{path} approval request not opened: {e}"
                );
            })?;
        Ok(DeleteApprovalStanding::Pending(id))
    })
    .await
    .map_err(|_| {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "unavailable",
            format!("{path} approval could not be checked; nothing ran. Try again."),
            true,
        )
    })?
    .map_err(|_: ()| {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "unavailable",
            format!("{path} approval could not be checked; nothing ran. Try again."),
            true,
        )
    })?;

    match standing {
        DeleteApprovalStanding::Allowed => Ok(()),
        DeleteApprovalStanding::Declined => Err(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "capability_denied",
            format!("A person declined {path} for this call."),
            false,
        )),
        DeleteApprovalStanding::Pending(id) | DeleteApprovalStanding::Ask(id) => {
            Err(SurfaceResult::NeedsHuman {
                handoff: Handoff {
                    handoff_id: id.to_string(),
                    approval: None,
                    kind: "approval".to_owned(),
                    title: handoff_title,
                    state: "pending".to_owned(),
                    expires_at: None,
                    target_path: path.to_owned(),
                },
                next: Some(NextCall {
                    after: "approval".to_owned(),
                    path: path.to_owned(),
                    args: None,
                }),
                cell_abort: None,
            })
        }
    }
}
