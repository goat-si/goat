//! The person worktree handoff command (Command::WorktreeHandoff from the UI) and the worktree binding it
//! shares with the worktree.handoff and worktree.restore MCP tools.

use std::path::{Path, PathBuf};

use goat2_contracts::{LogEvent, ThreadCard, ThreadId, WorkspaceStrategy};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::api::{Caller, Command, ErrorCode, SurfaceResult};
use crate::core::Host;
use crate::worktree::handoff_receipt::{Phase as HandoffPhase, Receipt as HandoffReceipt};
use crate::worktree::wiring::WorkspaceChangeGuard;
use crate::worktree::{
    git::{Git as WorktreeGit, GitOptions},
    prepare::{PrepareExtras, PrepareRequest},
    setup_script::default_shell,
};

pub(crate) struct BoundWorktree {
    // Keep a rebind, cleanup or restore from moving the target during setup and continuation.
    pub(crate) _checkout: crate::worktree::lease::SharedHold,
    pub(crate) workspace: goat2_contracts::ThreadWorkspace,
    pub(crate) card: ThreadCard,
    pub(crate) session_detached: bool,
    pub(crate) started_from_origin: bool,
}

pub(crate) fn receipt_error(error: std::io::Error) -> goat2_contracts::CommandError {
    let reason = if error.kind() == std::io::ErrorKind::AlreadyExists {
        crate::api::Reason::IdempotencyConflict
    } else {
        crate::api::Reason::UnknownOutcome
    };
    crate::api::command_error(reason, error.to_string())
}

pub(crate) fn managed_handoff_digest(
    host: &Host,
    thread_id: &ThreadId,
    path: &Path,
) -> std::io::Result<String> {
    let records = crate::worktree::managed_record::load(&host.options().data_dir)?;
    let record = records
        .iter()
        .find(|r| {
            r.thread_id == thread_id.as_str() && crate::worktree::managed_record::owns(r, path)
        })
        .ok_or_else(|| std::io::Error::other("The managed worktree identity has changed"))?;
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(record)?)))
}

#[inline(never)]
pub(crate) fn box_person_worktree_handoff(
    host: &Host,
    frame: Command,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = crate::api::CommandReply> + Send + '_>> {
    Box::pin(person_worktree_handoff(host, frame))
}

pub(crate) async fn person_worktree_handoff(
    host: &Host,
    frame: Command,
) -> crate::api::CommandReply {
    let arguments = serde_json::to_value(&frame).map_err(|_| {
        crate::api::command_error(
            crate::api::Reason::InvalidRequest,
            "Invalid worktree handoff",
        )
    })?;
    let Command::HandoffWorktree {
        thread_id,
        branch,
        base_ref,
        start_from_origin,
        run_setup_script,
        continuation_prompt,
        client_request_id,
        ..
    } = frame
    else {
        return Err(crate::api::command_error(
            crate::api::Reason::InvalidRequest,
            "Expected worktree handoff",
        ));
    };
    if continuation_prompt
        .as_ref()
        .is_some_and(|prompt| prompt.as_str().len() > goat2_contracts::limits::BLOB_THRESHOLD_BYTES)
    {
        return Err(crate::api::command_error(
            crate::api::Reason::PayloadTooLarge,
            "Continuation prompt is larger than 64 KB",
        ));
    }
    let _change = WorkspaceChangeGuard::acquire(host, &thread_id).ok_or_else(|| {
        crate::api::command_error(
            crate::api::Reason::ThreadRunning,
            "Another workspace change is in progress",
        )
    })?;
    let mut receipt =
        HandoffReceipt::load_or_reserve(&host.options().data_dir, &client_request_id, &arguments)
            .map_err(receipt_error)?;
    let marker = format!("{:x}", Sha256::digest(client_request_id.as_bytes()));
    let bound = match receipt.phase().clone() {
        HandoffPhase::Finished { result } => {
            return Ok(goat2_contracts::CommandValue {
                worktree_handoff: Some(result),
                ..Default::default()
            });
        }
        HandoffPhase::Planned => Box::pin(bind_worktree(
            host,
            None,
            &thread_id,
            Some(branch.as_str().to_owned()),
            base_ref.map(|v| v.as_str().to_owned()),
            start_from_origin,
            Some((&mut receipt, &marker)),
        ))
        .await
        .map_err(|err| match *err {
            SurfaceResult::Error { error } => goat2_contracts::CommandError {
                code: error.code,
                reason: error.reason,
                message: error.message,
                retryable: error.retryable,
                details: error.details,
            },
            _ => crate::api::command_error(
                crate::api::Reason::Internal,
                "Unexpected worktree handoff result",
            ),
        })?,
        HandoffPhase::Prepared {
            workspace,
            started_from_origin,
            ..
        }
        | HandoffPhase::Bound {
            workspace,
            started_from_origin,
        }
        | HandoffPhase::SetupRunning {
            workspace,
            started_from_origin,
        }
        | HandoffPhase::SetupFinished {
            workspace,
            started_from_origin,
            ..
        } => {
            let unknown = || {
                crate::api::command_error(
                    crate::api::Reason::UnknownOutcome,
                    "Could not verify the original worktree binding; no setup or continuation was repeated",
                )
            };
            let path = Path::new(workspace.worktree_path.as_deref().ok_or_else(unknown)?);
            let checkout = crate::worktree::lease::try_share(path).map_err(|_| unknown())?;
            let card = host.store().card(&thread_id).ok_or_else(unknown)?;
            crate::mcp::remote_dispatch::check_peer_workspace_binding(&card)
                .map_err(|error| *error)?;
            if card.archived_at.is_some()
                || receipt.managed_record_digest()
                    != Some(
                        managed_handoff_digest(host, &thread_id, path)
                            .map_err(receipt_error)?
                            .as_str(),
                    )
            {
                return Err(unknown());
            }
            if let HandoffPhase::Prepared {
                source_seq,
                source_created_at,
                ..
            } = receipt.phase()
            {
                let _fence = host.fence_lock(&thread_id).lock_owned().await;
                let lines = host
                    .store()
                    .read_after(&thread_id, 0)
                    .map_err(|_| unknown())?;
                let committed = lines.iter().any(|line| {
                    matches!(&line.event, LogEvent::ThreadChanged(change)
                    if change.workspace_handoff_id.as_deref() == Some(marker.as_str())
                    && change.workspace.as_ref().and_then(Option::as_ref) == Some(&workspace))
                });
                if !committed {
                    // Preparation was durable before acquiring the lease. Only finish that
                    // original bind when the source thread has not advanced in the meantime.
                    if crate::worktree::restore::card_is_busy(host, &card) {
                        return Err(unknown());
                    }
                    let appended = host
                        .append_decided(&thread_id, |current| {
                            if current.applied_seq != *source_seq
                                || current.created_at != *source_created_at
                                || current
                                    .workspace
                                    .as_ref()
                                    .is_some_and(|w| w.worktree_path.is_some())
                            {
                                return vec![];
                            }
                            vec![handoff_binding_event(workspace.clone(), Some(&marker))]
                        })
                        .map_err(|_| unknown())?;
                    if appended.is_none() {
                        return Err(unknown());
                    }
                } else if card.workspace.as_ref() != Some(&workspace) {
                    return Err(unknown());
                }
                receipt.bind(&marker).map_err(receipt_error)?;
            } else if card.workspace.as_ref() != Some(&workspace) {
                return Err(unknown());
            }
            BoundWorktree {
                _checkout: checkout,
                workspace,
                card,
                session_detached: false,
                started_from_origin,
            }
        }
    };
    crate::worktree::handoff_person::check_interrupt(&host.options().data_dir, "after_bind")
        .map_err(|e| *e)?;
    // After the durable bind, finish independently of the socket: cancellation cannot
    // release the workspace guards while a continuation is still entering the mailbox.
    // A separate task also keeps SendInput off the outer command's stack.
    let owner = host.clone();
    let result = tokio::spawn(async move {
        let _guard = _change;
        let bound = bound;
        crate::worktree::handoff_person::finish(
            &owner,
            &bound.card,
            &bound.workspace,
            bound.started_from_origin,
            crate::worktree::handoff_person::HandoffOptions {
                run_setup_script,
                continuation_prompt,
            },
            &mut receipt,
            &marker,
        )
        .await
    })
    .await
    .map_err(|_| {
        crate::api::command_error(
            crate::api::Reason::UnknownOutcome,
            "Handoff completion was interrupted; retry with the same request key",
        )
    })??;
    Ok(goat2_contracts::CommandValue {
        worktree_handoff: Some(result),
        ..Default::default()
    })
}

pub(crate) fn handoff_binding_event(
    workspace: goat2_contracts::ThreadWorkspace,
    marker: Option<&str>,
) -> LogEvent {
    LogEvent::ThreadChanged(Box::new(goat2_contracts::ThreadChanged {
        workspace: Some(Some(workspace)),
        workspace_handoff_id: marker.map(str::to_owned),
        ..Default::default()
    }))
}

pub(crate) async fn bind_worktree(
    host: &Host,
    caller: Option<&Caller>,
    thread_id: &ThreadId,
    branch: Option<String>,
    base_ref: Option<String>,
    start_from_origin: Option<bool>,
    mut receipt: Option<(&mut HandoffReceipt, &str)>,
) -> Result<BoundWorktree, Box<SurfaceResult>> {
    // Re-read card under the per-target-thread fence.
    let card = match host.store().card(thread_id) {
        Some(c) => c,
        None => {
            return Err(Box::new(SurfaceResult::err(
                ErrorCode::NotFound,
                "thread_not_found",
                format!("Thread '{thread_id}' was not found."),
                false,
            )));
        }
    };
    crate::mcp::remote_dispatch::check_peer_workspace_binding(&card).map_err(|error| {
        Box::new(SurfaceResult::err(
            error.code,
            error.reason,
            error.message,
            error.retryable,
        ))
    })?;
    if caller.is_none()
        && (card.archived_at.is_some() || crate::worktree::restore::card_is_busy(host, &card))
    {
        return Err(Box::new(SurfaceResult::err(
            ErrorCode::Conflict,
            "thread_busy",
            "Finish the turn before handing off the workspace",
            false,
        )));
    }
    if card
        .workspace
        .as_ref()
        .and_then(|w| w.worktree_path.as_deref())
        .is_some_and(|p| !p.trim().is_empty())
    {
        return Err(Box::new(SurfaceResult::err(
            ErrorCode::Conflict,
            "already_bound",
            "Thread is already bound to a worktree.",
            false,
        )));
    }

    // Check caller run liveness before git I/O, then release across git worktree creation.
    if let Some(caller) = caller {
        drop(host.fence(caller).await?);
    }

    let workspace_root = card
        .workspace
        .as_ref()
        .map(|w| w.root.clone())
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| card.engine.cwd.clone());
    let root_path = PathBuf::from(&workspace_root);
    let git = WorktreeGit::default();

    let Some(toplevel) = git_read(&git, &root_path, &["rev-parse", "--show-toplevel"]).await else {
        return Err(Box::new(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "not_a_git_repo",
            "Thread workspace is not a git repository.",
            false,
        )));
    };
    let repo_root = PathBuf::from(toplevel.trim());

    let mut branch_existed_before = false;
    if let Some(branch) = branch.as_deref() {
        let trimmed = branch.trim();
        let valid = git_read(&git, &repo_root, &["check-ref-format", "--branch", trimmed])
            .await
            .is_some();
        if !valid {
            return Err(Box::new(SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_branch",
                format!("Invalid git branch name '{trimmed}'."),
                false,
            )));
        }
        let ref_name = format!("refs/heads/{trimmed}");
        branch_existed_before = git_read(
            &git,
            &repo_root,
            &["show-ref", "--verify", "--quiet", &ref_name],
        )
        .await
        .is_some();
    }

    let base_ref = match base_ref.as_deref().map(str::trim) {
        Some(explicit) => {
            let verify_arg = format!("{explicit}^{{commit}}");
            if git_read(
                &git,
                &repo_root,
                &["rev-parse", "--verify", "--end-of-options", &verify_arg],
            )
            .await
            .is_none()
            {
                return Err(Box::new(SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_base_ref",
                    format!("Base ref '{explicit}' could not be resolved to a commit."),
                    false,
                )));
            }
            explicit.to_owned()
        }
        None => match git_read(
            &git,
            &repo_root,
            &["symbolic-ref", "--quiet", "--short", "HEAD"],
        )
        .await
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        {
            Some(current) => current,
            None => {
                if git_read(&git, &repo_root, &["rev-parse", "--verify", "HEAD"])
                    .await
                    .is_none()
                {
                    return Err(Box::new(SurfaceResult::err(
                        ErrorCode::FailedPrecondition,
                        "empty_repository",
                        "Repository has no commits yet; create an initial commit before handing off to a worktree.",
                        false,
                    )));
                }
                "HEAD".to_owned()
            }
        },
    };

    let start_from_origin = start_from_origin.unwrap_or(false);
    let mut strategy_json = json!({
        "type": "worktree",
        "baseRef": base_ref,
        "startFromOrigin": start_from_origin,
    });
    if let Some(branch) = branch.as_deref().map(str::trim) {
        strategy_json["branch"] = json!(branch);
    }
    let strategy: WorkspaceStrategy = match serde_json::from_value(strategy_json) {
        Ok(s) => s,
        Err(err) => {
            return Err(Box::new(invalid_params(format!(
                "invalid worktree strategy: {err}"
            ))));
        }
    };

    let project_title = repo_root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "repo".to_owned());
    let req = PrepareRequest {
        project_title,
        project_root: repo_root.clone(),
        strategy,
        default_dir: host.options().data_dir.join("worktrees"),
        worktrees_directory: String::new(),
        home: std::env::var_os("HOME").map(PathBuf::from),
        shell: default_shell(),
        extras: PrepareExtras::default(),
        resume: None,
        planned_branch: None,
    };

    let created_branch = !branch_existed_before;
    let preparation = if caller.is_some() {
        // An agent's handoff has no approval card: digest gates stay opt-in here (R1-L1b).
        crate::worktree::prepare::prepare_without_card(&git, &req).await
    } else {
        crate::worktree::prepare::prepare_deferred_setup(&git, &req).await
    };
    let prepared = match preparation {
        Ok(p) => p,
        Err(failure) => {
            if let Some(created) = &failure.created {
                cleanup_created_worktree(
                    &git,
                    &repo_root,
                    &created.path,
                    Some(&created.branch),
                    created_branch,
                )
                .await;
            }
            use goat2_contracts::PreparationFailureReason as R;
            let (code, reason) = match failure.reason {
                R::DiskSpace => (ErrorCode::ResourceExhausted, "disk_space"),
                R::BranchConflict => (ErrorCode::Conflict, "branch_conflict"),
                R::InvalidInput => (ErrorCode::InvalidRequest, "invalid_params"),
                _ => (ErrorCode::FailedPrecondition, "worktree_prepare_failed"),
            };
            return Err(Box::new(SurfaceResult::err(
                code,
                reason,
                failure.error,
                false,
            )));
        }
    };

    let worktree_path = prepared
        .workspace
        .worktree_path
        .clone()
        .unwrap_or_else(|| prepared.workspace.root.clone());
    let prepared_branch = prepared.workspace.branch.clone();
    let data_dir = &host.options().data_dir;
    let path = Path::new(&worktree_path);
    if let Some((receipt, marker)) = receipt.as_mut() {
        // The receipt and managed record precede lease acquisition. If cleanup already holds the
        // lease, keep that record for recovery instead of deleting a folder in use.
        crate::worktree::managed_record::insert(data_dir, path, &repo_root, thread_id.as_str())
            .and_then(|()| managed_handoff_digest(host, thread_id, path))
            .and_then(|digest| {
                receipt.transition(HandoffPhase::Prepared {
                    source_seq: card.applied_seq,
                    source_created_at: card.created_at.clone(),
                    workspace: prepared.workspace.clone(),
                    started_from_origin: prepared.started_from_origin,
                    bind_marker: marker.to_string(),
                    managed_record_digest: digest,
                })
            })
            .map_err(|error| {
                Box::new(SurfaceResult::err(
                    ErrorCode::UnknownOutcome,
                    "unknown_outcome",
                    format!("Could not record the prepared checkout: {error}"),
                    false,
                ))
            })?;
    }
    let checkout =
        crate::worktree::lease::try_share(Path::new(&worktree_path)).map_err(|reason| {
            Box::new(SurfaceResult::err(
                ErrorCode::Conflict,
                "in_use",
                reason,
                true,
            ))
        })?;

    let fenced = if let Some(caller) = caller {
        match host.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => {
                cleanup_created_worktree(
                    &git,
                    &repo_root,
                    &worktree_path,
                    prepared_branch.as_deref(),
                    created_branch,
                )
                .await;
                return Err(e);
            }
        }
    } else {
        host.fence_lock(thread_id).lock_owned().await
    };

    // Re-check binding under both the target-thread handoff fence and the caller run fence.
    if host
        .store()
        .card(&card.id)
        .and_then(|c| c.workspace)
        .and_then(|w| w.worktree_path)
        .is_some_and(|p| !p.trim().is_empty())
    {
        drop(fenced);
        cleanup_created_worktree(
            &git,
            &repo_root,
            &worktree_path,
            prepared_branch.as_deref(),
            created_branch,
        )
        .await;
        return Err(Box::new(SurfaceResult::err(
            ErrorCode::Conflict,
            "already_bound",
            "Thread is already bound to a worktree.",
            false,
        )));
    }

    let data_dir = &host.options().data_dir;
    let path = Path::new(&worktree_path);
    let busy = caller.is_none() && crate::worktree::restore::card_is_busy(host, &card);
    let mut recorded = receipt.is_some();
    let mut refused = None;
    let appended = host.append_decided(thread_id, |current| {
        if current.workspace != card.workspace
            || current.resolved_cwd() != card.resolved_cwd()
            || current.archived_at.is_some()
            || (caller.is_none()
                && (busy || current.active_run_id.is_some() || current.status != card.status))
        {
            refused = Some(SurfaceResult::err(
                ErrorCode::Conflict,
                "stale_workspace",
                "The thread or its workspace changed during handoff",
                false,
            ));
            return vec![];
        }
        if receipt.is_none()
            && crate::worktree::managed_record::insert(
                data_dir,
                path,
                &repo_root,
                thread_id.as_str(),
            )
            .is_err()
        {
            refused = Some(SurfaceResult::err(
                ErrorCode::Internal,
                "store_write_failed",
                "Could not record ownership of the new worktree",
                false,
            ));
            return vec![];
        }
        recorded = true;
        vec![handoff_binding_event(
            prepared.workspace.clone(),
            receipt.as_ref().map(|(_, m)| *m),
        )]
    });
    if appended.is_err() || refused.is_some() {
        if recorded {
            crate::worktree::managed_record::retire(data_dir, path).map_err(|_| {
                Box::new(SurfaceResult::err(
                    ErrorCode::Internal,
                    "store_write_failed",
                    "Could not retire the unbound worktree record",
                    false,
                ))
            })?;
        }
        drop(fenced);
        cleanup_created_worktree(
            &git,
            &repo_root,
            &worktree_path,
            prepared_branch.as_deref(),
            created_branch,
        )
        .await;
        return Err(Box::new(refused.unwrap_or_else(|| {
            SurfaceResult::err(
                ErrorCode::Internal,
                "store_write_failed",
                "Could not bind the new workspace",
                false,
            )
        })));
    }

    if let Some((receipt, marker)) = receipt {
        receipt.bind(marker).map_err(|_| {
            Box::new(SurfaceResult::err(
                ErrorCode::UnknownOutcome,
                "unknown_outcome",
                "The binding was committed; retry with the same request key",
                true,
            ))
        })?;
    }
    // Release caller run fence BEFORE asking the target actor to detach any idle session (avoids
    // ABBA deadlock when target == caller).
    drop(fenced);

    // If the target thread is currently idle, detach its old-checkout engine session immediately.
    // If a turn is running (e.g. caller handing off itself mid-turn), `Actor::finish_run_inner`
    // detaches the old session as soon as the turn completes and the next turn starts fresh in the
    // new worktree cwd.
    let session_detached = host.stop_idle_session_for_workspace(&card.id).await.is_ok();

    Ok(BoundWorktree {
        _checkout: checkout,
        workspace: prepared.workspace,
        card,
        session_detached,
        started_from_origin: prepared.started_from_origin,
    })
}

pub(crate) fn invalid_params(message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(ErrorCode::InvalidRequest, "invalid_params", message, false)
}

pub(crate) async fn git_read(git: &WorktreeGit, cwd: &Path, args: &[&str]) -> Option<String> {
    let out = git
        .run(
            "part5.git",
            cwd,
            args,
            GitOptions {
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )
        .await
        .ok()?;
    if out.success() && !out.stdout_truncated {
        Some(out.stdout)
    } else {
        None
    }
}

pub(crate) async fn cleanup_created_worktree(
    git: &WorktreeGit,
    repo_root: &Path,
    wt_path: &str,
    branch: Option<&str>,
    created_branch: bool,
) {
    // Only Git may remove the checkout it registered. On a refused removal leave
    // the directory and its branch for recovery.
    let removed = git
        .run(
            "part5.worktree_cleanup",
            repo_root,
            &["worktree", "remove", "--force", "--", wt_path],
            GitOptions::default(),
        )
        .await;
    if removed.is_ok()
        && created_branch
        && let Some(branch_name) = branch.filter(|b| !b.is_empty())
    {
        let _ = git
            .run(
                "part5.branch_cleanup",
                repo_root,
                &["branch", "-D", "--", branch_name],
                GitOptions {
                    allow_non_zero_exit: true,
                    ..Default::default()
                },
            )
            .await;
    }
}
