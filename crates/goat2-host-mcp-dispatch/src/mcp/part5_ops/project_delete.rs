//! `project.delete` MCP operation: the bot-thread guard, idempotency receipts and replay, the
//! preconditions and the delete itself.

use std::sync::Arc;

use goat2_contracts::{
    Project, ProjectId, ProjectReceiptToolKnown, ThreadCard, ThreadId, ThreadKind, ThreadStatus,
    WorktreePreparation,
};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use crate::api::{Caller, ErrorCode, SurfaceError, SurfaceResult};
use crate::core::Host;
use crate::core::commands::worktree_handoff::invalid_params;
use crate::projects::{
    ProjectKey, ProjectThreads,
    frames::{HostThreads, project_error},
};

use goat2_host_ports::mcp::part5_ops::*;

use super::{
    ProjectDeleteGuard, ensure_project_delete_human_approval, make_project_key, mcp_command_key,
    require_bot_caller, require_full_access,
};

/// Defense-in-depth `ProjectThreads` wrapper that refuses deleting any `ThreadKind::Bot` thread
/// even under `force: true`.
pub(super) struct NonBotProjectThreads {
    host: Host,
    inner: HostThreads,
}

impl NonBotProjectThreads {
    fn new(host: Host) -> Self {
        let inner = HostThreads::new(host.clone());
        Self { host, inner }
    }
}

impl ProjectThreads for NonBotProjectThreads {
    fn thread_ids(&self, project_id: &ProjectId) -> Result<Vec<ThreadId>, String> {
        let ids = self.inner.thread_ids(project_id)?;
        let mut bot_ids: Vec<String> = ids
            .iter()
            .filter(|id| {
                self.host
                    .store()
                    .card(id)
                    .is_some_and(|c| c.kind == ThreadKind::Bot)
            })
            .map(ToString::to_string)
            .collect();
        if !bot_ids.is_empty() {
            bot_ids.sort();
            return Err(format!(
                "Cannot delete project '{project_id}': bot thread(s) belong to it: {}.",
                bot_ids.join(", ")
            ));
        }
        Ok(ids)
    }

    fn delete_thread(&self, project_id: &ProjectId, thread_id: &ThreadId) -> Result<(), String> {
        if self
            .host
            .store()
            .card(thread_id)
            .is_some_and(|c| c.kind == ThreadKind::Bot)
        {
            return Err(format!(
                "Cannot delete bot thread '{thread_id}' during project deletion."
            ));
        }
        self.inner.delete_thread(project_id, thread_id)
    }
}

pub(super) fn canonical_project_delete_payload(args: &ProjectDeleteArgs) -> Value {
    json!({
        "projectId": args.project_id,
        "confirm": args.confirm,
        "force": args.force.unwrap_or(false),
        "clientRequestId": args.client_request_id,
    })
}

pub(super) fn project_delete_idempotency_key(
    caller: &Caller,
    args: &ProjectDeleteArgs,
) -> Result<(String, ProjectKey), Box<SurfaceResult>> {
    let force = args.force.unwrap_or(false);
    let key_str = mcp_command_key(caller, "project.delete", &args.client_request_id);
    let project_key = make_project_key(
        &key_str,
        &json!({
            "projectId": args.project_id,
            "confirm": args.confirm,
            "force": force,
        }),
    )?;
    Ok((key_str, project_key))
}

pub(super) fn project_delete_ok_result(
    project: &Project,
    force: bool,
    deleted_thread_count: usize,
) -> SurfaceResult {
    let notes = if force && deleted_thread_count > 0 {
        format!(
            "Project soft-deleted and {deleted_thread_count} idle thread(s) deleted; thread state/worktrees may be removed per host retention policy. The project workspace root directory was not directly removed."
        )
    } else {
        "Empty project soft-deleted; zero threads were deleted and the project workspace root directory was not directly removed.".to_owned()
    };
    SurfaceResult::ok(json!({
        "deleted": true,
        "projectId": project.id,
        "deletedAt": project.deleted_at,
        "workspaceRoot": project.workspace_root,
        "force": force,
        "deletedThreadCount": deleted_thread_count,
        "notes": notes,
    }))
}

pub(super) async fn lookup_projects_delete_receipt(
    caller: &Caller,
    projects: &Arc<crate::projects::Projects>,
    args: &ProjectDeleteArgs,
) -> Option<SurfaceResult> {
    let (_, project_key) = match project_delete_idempotency_key(caller, args) {
        Ok(pair) => pair,
        Err(res) => return Some(*res),
    };
    let projects = projects.clone();
    let project_id = args.project_id.clone();
    let force = args.force.unwrap_or(false);
    match tokio::task::spawn_blocking(move || {
        projects.replayed(&project_key, ProjectReceiptToolKnown::Delete, &project_id)
    })
    .await
    {
        Ok(Some(Ok(project))) => Some(project_delete_ok_result(&project, force, 0)),
        Ok(Some(Err(err))) => {
            let cmd_err = project_error(err);
            Some(
                SurfaceError {
                    code: cmd_err.code,
                    reason: cmd_err.reason,
                    message: cmd_err.message,
                    retryable: cmd_err.retryable,
                    details: cmd_err.details,
                }
                .into(),
            )
        }
        Ok(None) => None,
        Err(err) => Some(SurfaceResult::err(
            ErrorCode::Internal,
            "internal",
            err.to_string(),
            false,
        )),
    }
}

pub(super) enum DeleteKeyLookup {
    None,
    Replay(Box<SurfaceResult>),
    Mismatch,
    InProgress,
    Unknown,
}

pub(super) async fn lookup_project_delete_replay(
    host: &Host,
    caller: &Caller,
    projects: &Arc<crate::projects::Projects>,
    args: &ProjectDeleteArgs,
) -> Option<SurfaceResult> {
    let keys = host.keys();
    if matches!(keys.0, super::super::keys::Keys::Unavailable) {
        return Some(SurfaceResult::err(
            ErrorCode::Unavailable,
            "storage_failed",
            "The call could not be recorded, so nothing ran",
            true,
        ));
    }
    if let Some(store) = keys.durable().cloned() {
        let key = super::super::keys::key_for(
            caller.thread_id.as_str(),
            "project.delete",
            &args.client_request_id,
        );
        let payload = canonical_project_delete_payload(args);
        let now = super::super::keys::now_ms();
        let lookup = tokio::task::spawn_blocking(move || {
            let digest = store.digest(&payload);
            let boot = store.boot().to_owned();
            store.with_db(|db| {
                let row: Option<(String, String, Option<String>, String, i64)> = db
                    .query_row(
                        "SELECT args_digest, state, result, boot, expires_at FROM mcp_keys
                         WHERE thread_id = ?1 AND path = ?2 AND client_request_id = ?3",
                        params![key.0, key.1, key.2],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                    )
                    .optional()?;
                let Some((stored_digest, state, result, row_boot, expires_at)) = row else {
                    return Ok(DeleteKeyLookup::None);
                };
                if state == "completed" && expires_at <= now {
                    return Ok(DeleteKeyLookup::None);
                }
                if stored_digest != digest {
                    return Ok(DeleteKeyLookup::Mismatch);
                }
                if state == "completed" {
                    return Ok(match result.and_then(|s| serde_json::from_str(&s).ok()) {
                        Some(res) => DeleteKeyLookup::Replay(Box::new(res)),
                        None => DeleteKeyLookup::Unknown,
                    });
                }
                if state == "running" && row_boot == boot {
                    return Ok(DeleteKeyLookup::InProgress);
                }
                Ok(DeleteKeyLookup::Unknown)
            })
        })
        .await;
        match lookup {
            Ok(Ok(DeleteKeyLookup::Replay(res))) => return Some(*res),
            Ok(Ok(DeleteKeyLookup::Mismatch)) => {
                return Some(SurfaceResult::err(
                    ErrorCode::Conflict,
                    "idempotency_mismatch",
                    "Key already used with different arguments",
                    false,
                ));
            }
            Ok(Ok(DeleteKeyLookup::InProgress)) => {
                return Some(SurfaceResult::err(
                    ErrorCode::Conflict,
                    "in_progress",
                    "A project.delete call with this clientRequestId is already in progress.",
                    true,
                ));
            }
            Ok(Ok(DeleteKeyLookup::Unknown)) => {
                if let Some(res) = lookup_projects_delete_receipt(caller, projects, args).await {
                    return Some(res);
                }
                return Some(SurfaceResult::err(
                    ErrorCode::UnknownOutcome,
                    "outcome_unknown",
                    "The original call did not complete",
                    false,
                ));
            }
            Ok(Ok(DeleteKeyLookup::None)) => {}
            Ok(Err(_)) | Err(_) => {
                return Some(SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "storage_failed",
                    "The call could not be recorded, so nothing ran",
                    true,
                ));
            }
        }
    }

    lookup_projects_delete_receipt(caller, projects, args).await
}

pub(super) fn check_project_delete_preconditions(
    host: &Host,
    projects: &Arc<crate::projects::Projects>,
    project_id: &ProjectId,
    force: bool,
) -> Result<(Project, usize), Box<SurfaceError>> {
    let Some(project) = projects.get(project_id, false) else {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::NotFound,
            "project_not_found",
            format!("Project '{project_id}' was not found."),
            false,
        )));
    };

    let project_cards: Vec<ThreadCard> = host
        .store()
        .cards()
        .into_iter()
        .filter(|card| card.project_id.as_ref() == Some(project_id))
        .collect();

    let mut active_threads: Vec<String> = project_cards
        .iter()
        .filter(|card| {
            let runtime_active = host
                .runtime_of(&card.id)
                .is_some_and(|rt| rt.active_run.is_some());
            let preparing = card.workspace.as_ref().is_some_and(|w| {
                matches!(
                    w.preparation,
                    Some(WorktreePreparation::Preparing | WorktreePreparation::Unknown(_))
                )
            });
            card.active_run_id.is_some()
                || runtime_active
                || matches!(
                    card.status,
                    ThreadStatus::Running
                        | ThreadStatus::Queued
                        | ThreadStatus::NeedsYou
                        | ThreadStatus::Unknown(_)
                )
                || preparing
                || card.open_asks > 0
                || card.open_resends.unwrap_or(0) > 0
        })
        .map(|card| card.id.to_string())
        .collect();
    active_threads.sort();
    if !active_threads.is_empty() {
        let mut error = SurfaceError::new(
            ErrorCode::FailedPrecondition,
            "project_has_active_runs",
            format!(
                "Cannot delete project '{project_id}': active thread(s) are still running: {}.",
                active_threads.join(", ")
            ),
            false,
        );
        error.details = Some(json!({
            "projectId": project_id,
            "activeThreadIds": active_threads,
        }));
        return Err(Box::new(error));
    }

    let mut bot_threads: Vec<String> = project_cards
        .iter()
        .filter(|card| card.kind == ThreadKind::Bot)
        .map(|card| card.id.to_string())
        .collect();
    bot_threads.sort();
    if !bot_threads.is_empty() {
        let mut error = SurfaceError::new(
            ErrorCode::FailedPrecondition,
            "project_has_bot_threads",
            format!(
                "Cannot delete project '{project_id}': bot thread(s) belong to it and cannot be deleted via project.delete (even with force: true): {}.",
                bot_threads.join(", ")
            ),
            false,
        );
        error.details = Some(json!({
            "projectId": project_id,
            "botThreadIds": bot_threads,
        }));
        return Err(Box::new(error));
    }

    let mut all_thread_ids: Vec<String> = project_cards.iter().map(|c| c.id.to_string()).collect();
    all_thread_ids.sort();
    if !all_thread_ids.is_empty() && !force {
        let mut error = SurfaceError::new(
            ErrorCode::FailedPrecondition,
            "project_not_empty",
            format!(
                "Cannot delete project '{project_id}': {} idle thread(s) still belong to it. Pass force: true to delete the project and its idle threads.",
                all_thread_ids.len()
            ),
            false,
        );
        error.details = Some(json!({
            "projectId": project_id,
            "threadCount": all_thread_ids.len(),
            "threadIds": all_thread_ids,
        }));
        return Err(Box::new(error));
    }

    Ok((project, all_thread_ids.len()))
}

pub(super) async fn handle_project_delete(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let args: ProjectDeleteArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if !args.confirm {
        return invalid_params("confirm must be true to delete a project");
    }
    if let Err(err) = require_bot_caller(caller, "bots_only", "Only bots can delete projects.") {
        return (*err).into();
    }
    if let Err(err) = require_full_access(host, caller, "Project deletion") {
        return (*err).into();
    }

    let projects = match host.forge_state().projects() {
        Ok(p) => p.clone(),
        Err(reason) => {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "projects_unavailable",
                format!("Projects service unavailable: {reason}"),
                false,
            );
        }
    };

    // 1. Cross-restart durable replay check FIRST so replaying an already-completed
    //    `clientRequestId` succeeds without re-prompting the human or failing `project_not_found`.
    if let Some(replayed) = lookup_project_delete_replay(host, caller, &projects, &args).await {
        return replayed;
    }

    let force = args.force.unwrap_or(false);

    // 2. Check preconditions before opening any human confirmation card (never burns the key).
    let (project, idle_thread_count) =
        match check_project_delete_preconditions(host, &projects, &args.project_id, force) {
            Ok(pair) => pair,
            Err(err) => return (*err).into(),
        };

    // 3. Single-call person-only confirmation is ALWAYS required (even in `RuntimeMode::FullAccess`)
    //    and never burns `clientRequestId` while pending.
    if let Err(needs_or_denied) = ensure_project_delete_human_approval(
        host,
        caller,
        &project,
        force,
        idle_thread_count,
        &args.client_request_id,
    )
    .await
    {
        return needs_or_denied;
    }

    let (key_str, project_key) = match project_delete_idempotency_key(caller, &args) {
        Ok(pair) => pair,
        Err(res) => return *res,
    };

    // 4. Serialize concurrent approved executions for the same key.
    let _delete_guard = match ProjectDeleteGuard::acquire(&key_str) {
        Ok(g) => g,
        Err(err) => return (*err).into(),
    };

    // Re-check durable replay under the per-key guard.
    if let Some(replayed) = lookup_project_delete_replay(host, caller, &projects, &args).await {
        return replayed;
    }

    if let Err(e) = host.fence(caller).await {
        return *e;
    }

    let (_, idle_thread_count) =
        match check_project_delete_preconditions(host, &projects, &args.project_id, force) {
            Ok(pair) => pair,
            Err(err) => return (*err).into(),
        };

    // 5. Reserve the durable MCP key now that authorization, preconditions, and human approval
    //    have all succeeded.
    let keys = host.keys();
    if matches!(keys.0, super::super::keys::Keys::Unavailable) {
        return SurfaceResult::err(
            ErrorCode::Unavailable,
            "storage_failed",
            "The call could not be recorded, so nothing ran",
            true,
        );
    }
    let durable_store = keys.durable().cloned();
    let mcp_key = super::super::keys::key_for(
        caller.thread_id.as_str(),
        "project.delete",
        &args.client_request_id,
    );
    if let Some(store) = durable_store.clone() {
        let k = mcp_key.clone();
        let payload = canonical_project_delete_payload(&args);
        let reserved = tokio::task::spawn_blocking(move || {
            store.reserve(&k, &payload, super::super::keys::now_ms())
        })
        .await;
        match reserved {
            Ok(Ok(super::super::keys::Found::Reserved)) => {}
            Ok(Ok(super::super::keys::Found::Replay(res))) => return *res,
            Ok(Ok(super::super::keys::Found::Mismatch)) => {
                return SurfaceResult::err(
                    ErrorCode::Conflict,
                    "idempotency_mismatch",
                    "Key already used with different arguments",
                    false,
                );
            }
            Ok(Ok(super::super::keys::Found::Unknown)) => {
                if let Some(res) = lookup_projects_delete_receipt(caller, &projects, &args).await {
                    return res;
                }
                return SurfaceResult::err(
                    ErrorCode::UnknownOutcome,
                    "outcome_unknown",
                    "The original call did not complete",
                    false,
                );
            }
            Ok(Err(_)) | Err(_) => {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "storage_failed",
                    "The call could not be recorded, so nothing ran",
                    true,
                );
            }
        }
    }

    let project_id = args.project_id.clone();
    let threads = NonBotProjectThreads::new(host.clone());
    let projects_for_delete = projects.clone();
    let deleted = tokio::task::spawn_blocking(move || {
        projects_for_delete.delete(&project_id, force, Some(&project_key), &threads)
    })
    .await;

    let result = match deleted {
        Ok(Ok(project)) => {
            let deleted_thread_count = if force { idle_thread_count } else { 0 };
            project_delete_ok_result(&project, force, deleted_thread_count)
        }
        Ok(Err(err)) => {
            let cmd_err = project_error(err);
            SurfaceError {
                code: cmd_err.code,
                reason: cmd_err.reason,
                message: cmd_err.message,
                retryable: cmd_err.retryable,
                details: cmd_err.details,
            }
            .into()
        }
        Err(err) => SurfaceResult::err(ErrorCode::Internal, "internal", err.to_string(), false),
    };

    if let Some(store) = durable_store {
        let k = mcp_key;
        let r = result.clone();
        let (settle_release, settle_unknown) = match &r {
            SurfaceResult::Error { error } => {
                let fc = super::super::failure_classes::class_of(&error.reason)
                    .unwrap_or_else(|| super::super::failure_classes::c(error.code));
                let transient = matches!(
                    fc.code,
                    ErrorCode::Unavailable
                        | ErrorCode::Timeout
                        | ErrorCode::ResourceExhausted
                        | ErrorCode::Internal
                );
                let unknown = error.code == ErrorCode::UnknownOutcome
                    || fc.code == ErrorCode::UnknownOutcome
                    || (transient && !fc.nothing_ran);
                let release = !unknown
                    && if transient {
                        fc.nothing_ran
                    } else {
                        fc.releases_key
                    };
                (release, unknown)
            }
            _ => (false, false),
        };
        let _ = tokio::task::spawn_blocking(move || {
            if settle_release {
                store.release(&k)
            } else if settle_unknown {
                store.unknown(&k)
            } else {
                store.complete(&k, &r, super::super::keys::now_ms())
            }
        })
        .await;
    }

    result
}
