use goat2_contracts::ThreadId;

use crate::api::{Command, CommandError, CommandReply, CommandValue, Reason, command_error};
use crate::core::Host;
use crate::core::actor::Msg;

use super::attachments::create_attachment_upload_boxed;
use super::dedupe::{Executed, Refused};
use super::thread_helpers::ask;

/// create_phone_invite's refusals: fixed text, never the QR; nothing was made, so a resend runs again.
pub(super) fn invite_refusal(e: crate::phones::InviteError) -> Refused {
    use crate::phones::InviteError;
    match e {
        InviteError::Full => Refused::passing(
            Reason::PhonesFull,
            "this machine lists the most phones it can",
        ),
        InviteError::NotAvailable => Refused::passing(
            Reason::NotAvailable,
            "this machine's Pen service is not running",
        ),
        InviteError::NoRelay => Refused::passing(
            Reason::NotAvailable,
            "none of this machine's relays is one a phone may dial",
        ),
        InviteError::Node => {
            Refused::passing(Reason::NotAvailable, "the Pen node did not take the invite")
        }
    }
}
#[allow(unused_variables)]
pub(super) async fn execute_2(
    host: &Host,
    frame: Command,
    arrived: tokio::time::Instant,
) -> Executed {
    let store = host.inner.store.clone();
    match frame {
        // P5-W A2b: one cleanup run now (v1 runNow); the report is the answer and is published.
        Command::RunStorageCleanup { .. } => {
            match Box::pin(crate::worktree::cleanup_run::run(
                host,
                goat2_contracts::storage_cleanup::StorageCleanupTrigger::Manual,
            ))
            .await
            {
                Ok(report) => Ok(CommandValue {
                    storage_cleanup_report: Some(report),
                    ..CommandValue::default()
                }),
                Err(e) => Err(Refused::passing(Reason::Internal, e)),
            }
        }
        // v1 respondPreview (worktree/cleanup_run.rs respond_and_publish): ignored while the
        // preview is off; seen starts the one-day wait and republishes, confirm removes now.
        Command::RespondWorktreeCleanupPreview {
            preview_id,
            response,
            ..
        } => {
            match Box::pin(crate::worktree::cleanup_run::respond_and_publish(
                host,
                preview_id.0.clone(),
                response,
            ))
            .await
            {
                Ok(report) => Ok(CommandValue {
                    storage_cleanup_report: report,
                    ..CommandValue::default()
                }),
                Err(e) => Err(Refused::passing(Reason::Internal, e)),
            }
        }
        Command::GetThreadWorkspaceStatus { thread_id, .. } => {
            let status =
                crate::worktree::restore::get_thread_workspace_status(host, &thread_id).await;
            Ok(CommandValue {
                thread_workspace_status: Some(status),
                ..CommandValue::default()
            })
        }
        Command::ListWorktrees { .. } => Err(Refused::passing(
            Reason::NotAvailable,
            "storage cleanup is not available on this host yet",
        )),
        // P5-W A4: restore a thread's missing/cleaned worktree in place or start fresh (v1 ThreadWorkspaceService.restore).
        Command::RestoreThreadWorkspace {
            thread_id, mode, ..
        } => {
            use crate::worktree::restore::{RestoreErrorKind, restore_thread_workspace};
            use goat2_contracts::AgentSurfaceErrorCode as Code;
            match Box::pin(restore_thread_workspace(host, &thread_id, mode)).await {
                Ok(restored) => Ok(CommandValue {
                    thread_workspace_restore: Some(restored),
                    ..CommandValue::default()
                }),
                Err(err) => {
                    let code = match err.kind {
                        RestoreErrorKind::ThreadNotFound | RestoreErrorKind::ProjectUnavailable => {
                            Code::NotFound
                        }
                        RestoreErrorKind::NotAWorktreeThread
                        | RestoreErrorKind::RestartRequired => Code::FailedPrecondition,
                        RestoreErrorKind::Busy | RestoreErrorKind::SnapshotConflict => {
                            Code::Conflict
                        }
                        RestoreErrorKind::GitFailed
                        | RestoreErrorKind::SetupFailed
                        | RestoreErrorKind::VerifyFailed => Code::Internal,
                        RestoreErrorKind::Unavailable => Code::Unavailable,
                    };
                    let wire_error = CommandError {
                        code,
                        reason: err.wire_reason().to_string(),
                        message: err.message,
                        retryable: false,
                        details: None,
                    };
                    if err.passing {
                        Err(Refused::passing_error(wire_error))
                    } else {
                        Err(wire_error.into())
                    }
                }
            }
        }
        Command::RevertCheckpoint {
            thread_id,
            turn,
            restore_files,
            undo,
            ..
        } => {
            use crate::checkpoint::RestoreCheckpointError;
            use goat2_contracts::{AgentSurfaceErrorCode as Code, CheckpointRevertResult};

            let is_undo = undo == Some(true);
            let valid_args = (is_undo && turn.is_none()) || (!is_undo && turn.is_some());
            if !valid_args {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "Specify either a turn number or undo=true.",
                )
                .into());
            }

            let Some(card) = host.inner.store.card(&thread_id) else {
                return Err(command_error(Reason::ThreadNotFound, "thread not found").into());
            };

            let cwd = card.engine.cwd.clone();
            let canonical_cwd =
                std::fs::canonicalize(&cwd).unwrap_or_else(|_| std::path::PathBuf::from(&cwd));
            let check_idle = || -> Result<(), RestoreCheckpointError> {
                let Some(fresh) = host.inner.store.card(&thread_id) else {
                    return Err(RestoreCheckpointError::Busy(
                        "Thread is no longer available.".into(),
                    ));
                };
                if crate::worktree::restore::card_is_busy(host, &fresh) {
                    return Err(RestoreCheckpointError::Busy(
                        "Interrupt the current turn before reverting checkpoints.".into(),
                    ));
                }
                if restore_files
                    && !cwd.trim().is_empty()
                    && host.inner.store.cards().into_iter().any(|other| {
                        other.id != thread_id
                            && crate::worktree::restore::card_is_busy(host, &other)
                            && !other.engine.cwd.trim().is_empty()
                            && std::fs::canonicalize(&other.engine.cwd)
                                .unwrap_or_else(|_| std::path::PathBuf::from(&other.engine.cwd))
                                == canonical_cwd
                    })
                {
                    return Err(RestoreCheckpointError::Busy(
                        "Another active thread is using this workspace folder.".into(),
                    ));
                }
                Ok(())
            };
            if let Err(RestoreCheckpointError::Busy(message)) = check_idle() {
                return Err(Refused::passing_error(CommandError {
                    code: Code::Conflict,
                    reason: "busy".to_string(),
                    message,
                    retryable: false,
                    details: None,
                }));
            }

            if !restore_files {
                if is_undo {
                    if !host.inner.checkpoints.has_undo(&thread_id, &cwd).await {
                        return Err(Refused::passing(
                            Reason::NotAvailable,
                            "No revert undo snapshot is available for this thread.",
                        ));
                    }
                } else if let Some(target_turn) = turn
                    && target_turn > 0
                    && !host
                        .inner
                        .checkpoints
                        .has_checkpoint(&thread_id, &cwd, target_turn)
                        .await
                {
                    return Err(Refused::passing(
                        Reason::NotAvailable,
                        format!("No checkpoint found for turn {target_turn}."),
                    ));
                }
                return Ok(CommandValue {
                    checkpoint_revert: Some(CheckpointRevertResult {
                        thread_id,
                        reverted_to_turn: turn,
                        restored_files: false,
                        restored_commit: None,
                        undo_available: false,
                    }),
                    ..CommandValue::default()
                });
            }

            if cwd.trim().is_empty() {
                return Err(Refused::passing(
                    Reason::NotAvailable,
                    "This thread has no workspace directory.",
                ));
            }

            let restored = if is_undo {
                host.inner
                    .checkpoints
                    .undo_restore_checked(&thread_id, &cwd, check_idle)
                    .await
            } else {
                host.inner
                    .checkpoints
                    .restore_checkpoint_checked(
                        &thread_id,
                        &cwd,
                        turn.expect("validated above"),
                        check_idle,
                    )
                    .await
            };
            match restored {
                Ok(restored) => Ok(CommandValue {
                    checkpoint_revert: Some(CheckpointRevertResult {
                        thread_id,
                        reverted_to_turn: turn,
                        restored_files: true,
                        restored_commit: Some(restored.commit),
                        undo_available: restored.undo_available,
                    }),
                    ..CommandValue::default()
                }),
                Err(RestoreCheckpointError::Busy(message)) => {
                    Err(Refused::passing_error(CommandError {
                        code: Code::Conflict,
                        reason: "busy".to_string(),
                        message,
                        retryable: false,
                        details: None,
                    }))
                }
                Err(
                    err @ (RestoreCheckpointError::NotRepository
                    | RestoreCheckpointError::MissingCheckpoint(_)
                    | RestoreCheckpointError::MissingUndo(_)
                    | RestoreCheckpointError::Unsupported(_)),
                ) => Err(Refused::passing(Reason::NotAvailable, err.to_string())),
                Err(err @ (RestoreCheckpointError::Git(_) | RestoreCheckpointError::Io(_))) => {
                    Err(command_error(Reason::Internal, err.to_string()).into())
                }
            }
        }
        // C5-39 remove_worktree (P5-W, worktree/remove_host.rs): keyed. Refusals made before the
        // folder moved pass (a same-key retry runs again); an outcome after it is unknown and kept.
        Command::RemoveWorktree {
            client_request_id,
            path,
            thread_id,
            force,
            delete_branch,
            delete_unsaved_branch,
            ..
        } => {
            use crate::worktree::remove_host::{
                RemoveRefusal, RemoveRequest, host_remove_worktree_keyed,
            };
            let args = serde_json::json!([
                path.as_ref().map(|p| p.as_str()),
                thread_id.as_ref().map(|t| t.as_str()),
                force,
                delete_branch,
                delete_unsaved_branch
            ])
            .to_string();
            use goat2_contracts::AgentSurfaceErrorCode as Code;
            let request = RemoveRequest {
                path: path.map(|p| std::path::PathBuf::from(p.as_str())),
                thread_id: thread_id.map(|t| t.as_str().to_string()),
                force: force.unwrap_or(false),
                delete_branch: delete_branch.unwrap_or(false),
                delete_unsaved_branch: delete_unsaved_branch.unwrap_or(false),
                pending: None,
            };
            let refuse = |code: Code, reason: &str, message: String| Refused {
                error: CommandError {
                    code,
                    reason: reason.to_string(),
                    message,
                    retryable: false,
                    details: None,
                },
                passing: true,
                reconcile_fork: false,
            };
            // Receipts (replay, pending before the move, outcome after) live in remove_host.rs.
            match Box::pin(host_remove_worktree_keyed(
                host,
                &client_request_id,
                &args,
                &request,
            ))
            .await
            {
                Ok(removal) => Ok(CommandValue {
                    worktree_removal: Some(Box::new(removal)),
                    ..CommandValue::default()
                }),
                Err(RemoveRefusal::Conflict(m)) => {
                    Err(command_error(Reason::IdempotencyConflict, m).into())
                }
                Err(RemoveRefusal::Busy(m)) => Err(refuse(Code::FailedPrecondition, "busy", m)),
                Err(RemoveRefusal::MainCheckout(m)) => {
                    Err(refuse(Code::FailedPrecondition, "main_checkout", m))
                }
                Err(RemoveRefusal::ProjectFolder(m)) => {
                    Err(refuse(Code::FailedPrecondition, "project_folder", m))
                }
                Err(RemoveRefusal::UnsavedWork(m)) => {
                    Err(refuse(Code::FailedPrecondition, "unsaved_work", m))
                }
                Err(RemoveRefusal::InUse(m)) => Err(refuse(Code::Conflict, "in_use", m)),
                Err(RemoveRefusal::NotAWorktree(m)) => {
                    Err(refuse(Code::NotFound, "not_a_worktree", m))
                }
                Err(RemoveRefusal::Unavailable(m)) => {
                    Err(Refused::passing(Reason::NotAvailable, m))
                }
                // A GOAT 2 reason (v1 branchBlocker's default-branch refusal), passing.
                Err(RemoveRefusal::DefaultBranch(m)) => {
                    Err(refuse(Code::FailedPrecondition, "default_branch", m))
                }
                Err(RemoveRefusal::Unknown(m)) => {
                    Err(command_error(Reason::UnknownOutcome, m).into())
                }
            }
        }
        // C5-36: a URL to PUT one attachment's bytes to (assets/uploads.rs). The thread's upload
        // record keeps the answer, so the same key replays it after a restart or once the command
        // cache let it go, also after the URL expired; other arguments under it are a conflict.
        Command::CreateAttachmentUploadUrl {
            client_request_id,
            thread_id,
            attachment,
            ..
        } => create_attachment_upload_boxed(host, client_request_id, thread_id, attachment).await,
        // R-D phones: reached only on a host that serves no phones (with phones the command path above makes it)
        // slice 4's host part serves cancel_phone_invite; until then it passes, so a resend runs again then
        // C5-38: answered above where crate::cua::status serves it (macOS); elsewhere it passes
        // C5-47: list_computer_use_apps is answered above as a reserved read; revoke_computer_use_app
        // is a keyed write for UI clients only (never exposed to MCP).
        Command::ListComputerUseApps { .. } => Err(Refused::passing(
            Reason::NotAvailable,
            "computer use apps are not available on this host",
        )),
        Command::ListDesktopApps { .. } => Err(Refused::passing(
            Reason::NotAvailable,
            "desktop apps listing is not available on this host",
        )),
        Command::RevokeComputerUseApp { thread_id, app, .. } => {
            Box::pin(revoke_computer_use_app(host, thread_id, app)).await
        }
        Command::StopComputerUse { reason, .. } => {
            let reason_str = reason
                .as_deref()
                .unwrap_or(crate::cua::leases::EMERGENCY_STOP_ESC_REASON);
            let _ = host.emergency_stop_computer_use(reason_str).await;
            let state = host.inner.computer_use_state.borrow().clone();
            Ok(CommandValue {
                computer_use_state: Some(state),
                ..CommandValue::default()
            })
        }
        Command::ResumeComputerUse { .. } => {
            let _ = host.resume_computer_use_emergency_stop().await;
            let state = host.inner.computer_use_state.borrow().clone();
            Ok(CommandValue {
                computer_use_state: Some(state),
                ..CommandValue::default()
            })
        }
        Command::ComputerUsePermissions { .. } => Err(Refused::passing(
            Reason::NotAvailable,
            "computer use permissions are not available on this host",
        )),
        Command::CreatePhoneInvite { .. } | Command::CancelPhoneInvite { .. } => {
            Err(Refused::passing(
                Reason::NotAvailable,
                "phones are not available on this host",
            ))
        }
        Command::AnswerPhonePairing {
            pairing_id, accept, ..
        } => match host.inner.phones.get() {
            None => Err(Refused::passing(
                Reason::NotAvailable,
                "phones are not available on this host",
            )),
            Some(phones) => {
                use crate::phones::AnswerError;
                // the phone's 200 names this machine: no accept before its identity is known
                let answered = if accept && crate::api::WsHost::this_machine(host).is_none() {
                    Err(AnswerError::NotAvailable)
                } else {
                    phones.answer(&pairing_id, accept).await
                };
                match answered {
                    Ok(()) => Ok(CommandValue::default()),
                    Err(AnswerError::NotFound) => Err(command_error(
                        Reason::PairingNotFound,
                        "no such phone pairing waits",
                    )
                    .into()),
                    Err(AnswerError::AlreadyAnswered) => Err(command_error(
                        Reason::AlreadyAnswered,
                        "the phone pairing was answered already",
                    )
                    .into()),
                    Err(AnswerError::Full) => Err(command_error(
                        Reason::PhonesFull,
                        "this machine lists the most phones it can",
                    )
                    .into()),
                    // nothing changed and the pairing still waits: a resend tries again
                    Err(AnswerError::NotSaved) => Err(Refused::passing(
                        Reason::PhonesNotSaved,
                        "the phone could not be saved; the pairing still waits",
                    )),
                    Err(AnswerError::NotAvailable) => Err(Refused::passing(
                        Reason::NotAvailable,
                        "this machine's identity is not known yet",
                    )),
                }
            }
        },
        // R-D phones slice 3b: fails toward revoking; the save failure is reported after
        Command::RemovePhones { phone_ids, .. } => match host.inner.phones.get() {
            None => Err(Refused::passing(
                Reason::NotAvailable,
                "phones are not available on this host",
            )),
            Some(phones) => match phones.remove(&phone_ids).await {
                Ok(()) => Ok(CommandValue::default()),
                Err(crate::phones::RemoveError::NotSaved) => Err(command_error(
                    Reason::PhonesNotSaved,
                    "the phones were removed, but the list could not be saved",
                )
                .into()),
                // passing: a resend asks again and gets the node's state then
                Err(crate::phones::RemoveError::NotRevokedAtNode) => Err(Refused::passing(
                    Reason::PhonesNotRevokedAtNode,
                    "the phones were removed here, but the Pen node has not taken the change yet",
                )),
            },
        },
        // C5-23: served by P3-F's files module on the connection (files/ws.rs, before this command
        // path); a caller that reaches here without one gets a passing refusal.
        Command::BrowseDirectory { .. } => Err(Refused::passing(
            Reason::NotAvailable,
            "browsing the host's folders is not available in this host build yet",
        )),
        Command::TerminalOpenTui {
            thread_id,
            cols,
            rows,
            ..
        } => {
            if let Some(problem) = crate::terminal::ws::grid_problem(cols, rows) {
                return Err(command_error(Reason::InvalidRequest, problem).into());
            }
            let info = ask(host, &thread_id, |reply| Msg::OpenTui((cols, rows), reply)).await?;
            Ok(CommandValue {
                thread_id: Some(thread_id),
                terminal: Some(crate::terminal::ws::summary(info)),
                ..Default::default()
            })
        }
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}
/// C5-47: list the always-allowed desktop apps of `thread_id` (reserved read, boxed off the
/// command dispatcher stack).
pub(super) async fn list_computer_use_apps(host: &Host, thread_id: ThreadId) -> CommandReply {
    let Some(desk) = host.cua_desk().cloned() else {
        return Err(command_error(
            Reason::NotAvailable,
            "computer use apps are not available on this host",
        ));
    };
    let tid = thread_id.clone();
    let apps = tokio::task::spawn_blocking(move || desk.always_allowed_apps(&tid))
        .await
        .map_err(|_| command_error(Reason::Internal, "could not read computer use apps"))?
        .map_err(|err| match err {
            crate::cua::desk::DeskError::NotFound => command_error(
                Reason::ThreadNotFound,
                format!("thread {thread_id} not found"),
            ),
            crate::cua::desk::DeskError::Unavailable => command_error(
                Reason::NotAvailable,
                "computer use apps are not available on this host",
            ),
            crate::cua::desk::DeskError::Conflict | crate::cua::desk::DeskError::Store(_) => {
                command_error(Reason::Internal, "could not read computer use apps")
            }
        })?;
    Ok(CommandValue {
        computer_use_apps: Some(goat2_contracts::ComputerUseApps {
            thread_id,
            apps: apps
                .into_iter()
                .map(|app| goat2_contracts::ComputerUseApp { app })
                .collect(),
        }),
        ..CommandValue::default()
    })
}

/// C5-47: revoke an always-allowed desktop app of `thread_id` (keyed UI-only write, idempotent on
/// absent grants, boxed off the `execute_2` stack).
async fn revoke_computer_use_app(host: &Host, thread_id: ThreadId, app: String) -> Executed {
    let Some(desk) = host.cua_desk().cloned() else {
        return Err(Refused::passing(
            Reason::NotAvailable,
            "computer use apps are not available on this host",
        ));
    };
    let tid = thread_id.clone();
    let apps = tokio::task::spawn_blocking(move || desk.revoke(&tid, &app))
        .await
        .map_err(|_| Refused::passing(Reason::Internal, "could not revoke computer use app"))?
        .map_err(|err| match err {
            crate::cua::desk::DeskError::NotFound => Refused::passing(
                Reason::ThreadNotFound,
                format!("thread {thread_id} not found"),
            ),
            crate::cua::desk::DeskError::Unavailable => Refused::passing(
                Reason::NotAvailable,
                "computer use apps are not available on this host",
            ),
            crate::cua::desk::DeskError::Conflict => Refused {
                error: CommandError {
                    code: goat2_contracts::AgentSurfaceErrorCode::Conflict,
                    reason: "conflict".to_owned(),
                    message: "thread changed while revoking computer use app; retry".to_owned(),
                    retryable: true,
                    details: None,
                },
                passing: true,
                reconcile_fork: false,
            },
            crate::cua::desk::DeskError::Store(_) => {
                Refused::passing(Reason::Internal, "could not revoke computer use app")
            }
        })?;
    Ok(CommandValue {
        computer_use_apps: Some(goat2_contracts::ComputerUseApps {
            thread_id,
            apps: apps
                .into_iter()
                .map(|app| goat2_contracts::ComputerUseApp { app })
                .collect(),
        }),
        ..CommandValue::default()
    })
}

/// G37: zero-TCC-prompt desktop apps & visible windows listing for the composer `@` picker
/// (reserved read, boxed off the command dispatcher stack).
pub(super) async fn list_desktop_apps(host: &Host, thread_id: Option<ThreadId>) -> CommandReply {
    if !host.serves_desktop_apps() {
        return Err(command_error(
            Reason::NotAvailable,
            "desktop apps listing is not available on this host",
        ));
    }
    let desk = host.cua_desk().cloned();
    let provider = host.desktop_apps_provider().cloned();
    let settings = host.inner.settings.get();
    let computer_use_disabled_by_setting = !settings.computer_use_enabled
        || settings
            .disabled_built_in_skills
            .iter()
            .any(|s| s == "computer-use");
    let has_app_engine = host.inner.opts.app_engine.is_some();
    let computer_use_enabled = has_app_engine && !computer_use_disabled_by_setting;
    let home_dir = host.inner.opts.skills_home_dir.clone();

    let listing = tokio::task::spawn_blocking(move || {
        let always_allowed = match (&desk, &thread_id) {
            (Some(d), Some(tid)) => d.always_allowed_apps(tid).unwrap_or_default(),
            _ => Vec::new(),
        };
        let ctx = crate::cua::desktop_apps::ListDesktopAppsContext {
            thread_id,
            always_allowed_apps: &always_allowed,
            computer_use_enabled,
            computer_use_disabled_by_setting,
            has_app_engine,
            home_dir: home_dir.as_deref(),
        };
        crate::cua::desktop_apps::list_desktop_apps(&ctx, provider.as_deref())
    })
    .await
    .map_err(|_| command_error(Reason::Internal, "could not list desktop apps"))?;

    Ok(CommandValue {
        desktop_apps: Some(listing),
        ..CommandValue::default()
    })
}

/// `handoff_take_over`: the thread, an open request and its kind are checked here; the take over
/// itself goes to the lane that owns the tab (P3-B) or desktop (P3-U), which this host build does
/// not have yet.
#[allow(clippy::result_large_err)]
pub(super) fn handoff_take_over(
    host: &Host,
    thread_id: &goat2_contracts::ThreadId,
    request_id: &goat2_contracts::RequestId,
) -> CommandReply {
    let fold = host.inner.store.fold(thread_id).ok_or_else(|| {
        command_error(
            Reason::ThreadNotFound,
            format!("thread {thread_id} not found"),
        )
    })?;
    let request = fold
        .open_requests
        .iter()
        .find(|q| q.request_id == *request_id)
        .ok_or_else(|| command_error(Reason::RequestNotFound, "request is not open"))?;
    if request.kind != goat2_contracts::RequestKind::Handoff {
        return Err(command_error(
            Reason::InvalidRequest,
            "only a handoff request can be taken over",
        ));
    }
    Err(command_error(
        Reason::NotAvailable,
        "taking over an agent's screen is not available in this host build yet",
    ))
}
