//! Command parts 2 and 3 of `execute_part`, with worktree removal.

use super::*;

#[allow(unused_variables)]
pub(super) async fn execute_2(
    host: &Host,
    frame: Command,
    arrived: tokio::time::Instant,
) -> Executed {
    let store = host.inner.store.clone();
    match frame {
        // P5-W A2b: one cleanup run now (v1 runNow), or the active one joined (lane WC). Without
        // `background` the answer is that run's report; with it, the run as soon as it is accepted.
        Command::RunStorageCleanup { background, .. } => {
            match Box::pin(crate::worktree::cleanup_run::run_command(host, background)).await {
                Ok((report, run)) => Ok(CommandValue {
                    storage_cleanup_report: report.map(Box::new),
                    storage_cleanup_run: run.map(Box::new),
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
            background,
            ..
        } => {
            match Box::pin(crate::worktree::cleanup_run::respond_and_publish(
                host,
                preview_id.0.clone(),
                response,
                background,
            ))
            .await
            {
                Ok((report, run)) => Ok(CommandValue {
                    storage_cleanup_report: report.map(Box::new),
                    storage_cleanup_run: run.map(Box::new),
                    ..CommandValue::default()
                }),
                Err(e) => Err(Refused::passing(Reason::Internal, e)),
            }
        }
        Command::GetThreadWorkspaceStatus { thread_id, .. } => {
            let status =
                crate::worktree::restore::get_thread_workspace_status(host, &thread_id).await;
            Ok(CommandValue {
                thread_workspace_status: Some(Box::new(status)),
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
                    thread_workspace_restore: Some(Box::new(restored)),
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
            if is_undo == turn.is_some() {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "Specify either a turn number or undo=true.",
                )
                .into());
            }

            let Some(card) = host.inner.store.card(&thread_id) else {
                return Err(command_error(Reason::ThreadNotFound, "thread not found").into());
            };

            let cwd = if restore_files {
                match crate::worktree::wiring::resolve_thread_cwd(&card).await {
                    Ok(path) => path,
                    Err(err) => {
                        return Err(Refused::passing(
                            Reason::NotAvailable,
                            format!(
                                "{err} Rewinding the conversation still works; only files are not restored."
                            ),
                        ));
                    }
                }
            } else {
                card.resolved_cwd().to_owned()
            };
            // The idle check below runs again under the restore's locks, so it must not touch the disk:
            // the folders it compares are made canonical here, bounded and off the workers (a folder
            // that never answers would otherwise park this worker; P0 2026-12-05).
            let canonical_cwd = if restore_files {
                let probe_cwd = cwd.clone();
                goat2_host_worktree::fs_gate::probe(cwd.clone(), move || {
                    std::fs::canonicalize(&probe_cwd)
                        .unwrap_or_else(|_| std::path::PathBuf::from(&probe_cwd))
                })
                .await
                .map_err(|err| {
                    Refused::passing_error(
                        goat2_host_ports::ws::remote_panel::validate::fs_gate_error(err),
                    )
                })?
            } else {
                std::path::PathBuf::from(&cwd)
            };
            // Every live folder is probed once here, bounded and off the workers: one that does not
            // answer is then known to the gate, so the idle check below (which resolves folders
            // again where it decides, under the restore's locks) answers at once for it instead of
            // waiting the probe bound.
            if restore_files {
                warm_thread_folders(host).await;
            }
            let check_idle = || -> Result<(), RestoreCheckpointError> {
                let Some(fresh) = host.inner.store.card(&thread_id) else {
                    return Err(RestoreCheckpointError::Busy(
                        "Thread is no longer available.".into(),
                    ));
                };
                if restore_files {
                    // Resolved again where it decides (bounded): a link retargeted since is caught.
                    let fresh_cwd =
                        crate::worktree::wiring::resolve_existing_thread_cwd(&fresh).map_err(
                            |err| {
                                RestoreCheckpointError::Unsupported(format!(
                                    "{err} Rewinding the conversation still works; only files are not restored."
                                ))
                            },
                        )?;
                    let fresh_canon = match canonical_blocking(std::path::Path::new(&fresh_cwd)) {
                        Ok(canonical) => canonical,
                        Err(err) if err.kind() == std::io::ErrorKind::TimedOut => {
                            return Err(RestoreCheckpointError::Unsupported(format!(
                                "{err} Rewinding the conversation still works; only files are not restored."
                            )));
                        }
                        Err(_) => std::path::PathBuf::from(&fresh_cwd),
                    };
                    if fresh_canon != canonical_cwd {
                        return Err(RestoreCheckpointError::Unsupported(
                            "Cannot restore files because this thread's workspace directory changed. Rewinding the conversation still works; only files are not restored."
                                .into(),
                        ));
                    }
                }
                if crate::worktree::restore::card_is_busy(host, &fresh) {
                    return Err(RestoreCheckpointError::Busy(
                        "Interrupt the current turn before reverting checkpoints.".into(),
                    ));
                }
                if restore_files && !cwd.trim().is_empty() {
                    for other in host.inner.store.cards() {
                        let folder = other.resolved_cwd();
                        if other.id == thread_id
                            || folder.trim().is_empty()
                            || !crate::worktree::restore::card_is_busy(host, &other)
                        {
                            continue;
                        }
                        // Resolved where it decides (bounded), as before the probes were bounded:
                        // a link retargeted onto this folder since is caught. One that does not
                        // answer may be this folder: fail closed.
                        let same = match canonical_blocking(std::path::Path::new(folder)) {
                            Ok(canonical) => canonical == canonical_cwd,
                            Err(err) if err.kind() == std::io::ErrorKind::TimedOut => {
                                return Err(RestoreCheckpointError::Busy(format!(
                                    "Another active thread's workspace folder ({folder}) is not responding, so this restore cannot tell whether it uses the same folder. Try again later."
                                )));
                            }
                            Err(_) => std::path::Path::new(folder) == canonical_cwd,
                        };
                        if same {
                            return Err(RestoreCheckpointError::Busy(
                                "Another active thread is using this workspace folder.".into(),
                            ));
                        }
                    }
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
                    if !host
                        .inner
                        .forge
                        .checkpoints()
                        .has_undo(&thread_id, &cwd)
                        .await
                    {
                        return Err(Refused::passing(
                            Reason::NotAvailable,
                            "No revert undo snapshot is available for this thread.",
                        ));
                    }
                } else if let Some(target_turn) = turn
                    && target_turn > 0
                    && !host
                        .inner
                        .forge
                        .checkpoints()
                        .has_checkpoint(&thread_id, &cwd, target_turn)
                        .await
                {
                    return Err(Refused::passing(
                        Reason::NotAvailable,
                        format!("No checkpoint found for turn {target_turn}."),
                    ));
                }
                return Ok(CommandValue {
                    checkpoint_revert: Some(Box::new(CheckpointRevertResult {
                        thread_id,
                        reverted_to_turn: turn,
                        restored_files: false,
                        restored_commit: None,
                        undo_available: false,
                    })),
                    ..CommandValue::default()
                });
            }

            if cwd.trim().is_empty() {
                return Err(Refused::passing(
                    Reason::NotAvailable,
                    "This thread has no workspace directory. Rewinding the conversation still works; only files are not restored.",
                ));
            }

            let expected_dir = card
                .workspace
                .as_ref()
                .and_then(|w| w.worktree_path.as_deref())
                .filter(|p| !p.trim().is_empty())
                .unwrap_or(&cwd);
            let restored = if is_undo {
                host.inner
                    .forge
                    .checkpoints()
                    .undo_restore_checked(&thread_id, &cwd, expected_dir, check_idle)
                    .await
            } else {
                host.inner
                    .forge
                    .checkpoints()
                    .restore_checkpoint_checked(
                        &thread_id,
                        &cwd,
                        expected_dir,
                        turn.expect("validated above"),
                        check_idle,
                    )
                    .await
            };
            match restored {
                Ok(restored) => Ok(CommandValue {
                    checkpoint_revert: Some(Box::new(CheckpointRevertResult {
                        thread_id,
                        reverted_to_turn: turn,
                        restored_files: true,
                        restored_commit: Some(restored.commit),
                        undo_available: restored.undo_available,
                    })),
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
                Err(RestoreCheckpointError::ThreadGone) => {
                    Err(command_error(Reason::ThreadNotFound, "thread not found").into())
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
        frame @ Command::RemoveWorktree { .. } => {
            Box::pin(remove_worktree_command(host, frame, None)).await
        }
        // P5-09: removes a linked worktree's build output (goat2-host-worktree build_artifacts.rs).
        // Refusals come before anything is removed, so they pass and a same-key retry runs again.
        Command::CleanWorktreeBuildArtifacts { path, .. } => {
            let ctx = crate::worktree::inventory::host_context(host)
                .map_err(|e| Refused::passing(Reason::NotAvailable, e.to_string()))?;
            let target = std::path::Path::new(path.as_str());
            let git = crate::worktree::git::Git::default();
            // Asked under the worktree's lease, right before anything is removed.
            let terminal = async |p: &std::path::Path| {
                host.inner
                    .files
                    .terminals()
                    .open_terminals()
                    .await
                    .reason(p)
            };
            match crate::worktree::build_artifacts::clean(&git, &ctx, target, terminal).await {
                Ok(done) => Ok(CommandValue {
                    worktree_build_artifacts_cleanup: Some(Box::new(done)),
                    ..CommandValue::default()
                }),
                Err(refusal) => {
                    let (code, reason, message) = refusal.wire();
                    let error = CommandError {
                        code,
                        reason: reason.into(),
                        message,
                        retryable: false,
                        details: None,
                    };
                    Err(Refused {
                        error,
                        passing: true,
                        reconcile_fork: false,
                    })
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
        Command::DeleteAttachmentUpload { attachment_id, .. } => {
            delete_attachment_upload_boxed(host, attachment_id).await
        }
        // R-D phones: reached only on a host that serves no phones (with phones the command path above makes it)
        // slice 4's host part serves cancel_phone_invite; until then it passes, so a resend runs again then
        // C5-38 / WL-101 / WL-201: answered above where crate::cua::status serves it (macOS,
        // Windows, and Linux); elsewhere it passes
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
        Command::NativeAppIconUrl { .. } | Command::SurfaceIconUrl { .. } => Err(Refused::passing(
            Reason::NotAvailable,
            "native app icons are not available on this host",
        )),
        // Settings > Devices setup changes (configure, tool update, a physical device's control):
        // keyed writes, answered once per request key (its reads are reserved reads above).
        Command::DeviceSettings { request, .. } => {
            let value = Box::pin(super::device_settings::run(host, &request)).await?;
            Ok(CommandValue {
                device_settings: Some(Box::new(value)),
                ..CommandValue::default()
            })
        }
        Command::CloudAgent { request, .. } => {
            Ok(Box::pin(super::cloud_agent::run(host, &request)).await?)
        }
        // Settings > Bots & Channels: this machine's bots (a reserved read; this arm only answers a
        // frame that reached the write path).
        Command::ListBots { .. } => Ok(list_bots_value(host)),
        // Fleet > Routing names another machine; this machine's own Remote MCP Connect is its local
        // /api/fleet/remote-mcp routes.
        Command::FleetRouting { .. } => Err(Refused::passing(
            Reason::InvalidRequest,
            "fleet_routing names another machine",
        )),
        Command::RevokeComputerUseApp { thread_id, app, .. } => {
            Box::pin(revoke_computer_use_app(host, thread_id, app)).await
        }
        Command::ComputerUseInstallDriver { .. } => {
            Box::pin(super::computer_use::install_computer_use_driver(host)).await
        }
        Command::StopComputerUse { reason, .. } => {
            let reason_str = reason
                .as_deref()
                .unwrap_or(crate::cua::leases::EMERGENCY_STOP_ESC_REASON);
            let _ = host.emergency_stop_computer_use(reason_str).await;
            let state = host.inner.screen.computer_use_state().borrow().clone();
            Ok(CommandValue {
                computer_use_state: Some(Box::new(state)),
                ..CommandValue::default()
            })
        }
        Command::ResumeComputerUse { .. } => {
            let _ = host.resume_computer_use_emergency_stop().await;
            let state = host.inner.screen.computer_use_state().borrow().clone();
            Ok(CommandValue {
                computer_use_state: Some(Box::new(state)),
                ..CommandValue::default()
            })
        }
        Command::ComputerUsePermissions { .. } => Err(Refused::passing(
            Reason::NotAvailable,
            "computer use permissions are not available on this host",
        )),
        // create_phone_invite runs before this match (its QR is never kept for a replay)
        Command::CreatePhoneInvite { .. } => Err(Refused::passing(
            Reason::NotAvailable,
            "phones are not available on this host",
        )),
        Command::CancelPhoneInvite { invite_id, .. } => match host.inner.mesh.phones().get() {
            None => Err(Refused::passing(
                Reason::NotAvailable,
                "phones are not available on this host",
            )),
            Some(phones) => match phones.cancel_invite(&invite_id).await {
                Ok(()) => Ok(CommandValue::default()),
                Err(e) => Err(invite_refusal(e)),
            },
        },
        Command::AnswerPhonePairing {
            pairing_id, accept, ..
        } => match host.inner.mesh.phones().get() {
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
        Command::RemovePhones { phone_ids, .. } => match host.inner.mesh.phones().get() {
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
                terminal: Some(Box::new(crate::terminal::ws::summary(info))),
                ..Default::default()
            })
        }
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}

pub(crate) async fn remove_peer_thread_worktree(
    host: &Host,
    frame: Command,
    key: &str,
) -> CommandReply {
    Box::pin(remove_worktree_command(host, frame, Some(key)))
        .await
        .map_err(|refusal| refusal.error)
}

pub(super) async fn remove_worktree_command(
    host: &Host,
    frame: Command,
    peer_key: Option<&str>,
) -> Executed {
    let Command::RemoveWorktree {
        client_request_id,
        path,
        thread_id,
        force,
        delete_branch,
        delete_unsaved_branch,
        ..
    } = frame
    else {
        return Err(command_error(Reason::InvalidRequest, "Expected remove_worktree").into());
    };
    use crate::worktree::remove_host::{
        RemoveRefusal, RemoveRequest, host_remove_worktree_keyed, host_remove_worktree_peer_keyed,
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
        cleanup: false,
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
    let removed = match peer_key {
        Some(key) => Box::pin(host_remove_worktree_peer_keyed(host, key, &args, &request)).await,
        None => {
            Box::pin(host_remove_worktree_keyed(
                host,
                &client_request_id,
                &args,
                &request,
            ))
            .await
        }
    };
    match removed {
        Ok(removal) => Ok(CommandValue {
            worktree_removal: Some(Box::new(removal)),
            ..CommandValue::default()
        }),
        Err(e @ RemoveRefusal::RemoteBranchDeletionUnsupported) => Err(refuse(
            Code::FailedPrecondition,
            "remote_branch_delete_unsupported",
            e.message().to_owned(),
        )),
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
        Err(RemoveRefusal::NotAWorktree(m)) => Err(refuse(Code::NotFound, "not_a_worktree", m)),
        Err(RemoveRefusal::Unavailable(m)) => Err(Refused::passing(Reason::NotAvailable, m)),
        // A GOAT 2 reason (v1 branchBlocker's default-branch refusal), passing.
        Err(RemoveRefusal::DefaultBranch(m)) => {
            Err(refuse(Code::FailedPrecondition, "default_branch", m))
        }
        Err(RemoveRefusal::Unknown(m)) => Err(command_error(Reason::UnknownOutcome, m).into()),
        // Only an MCP call of the Pool's main bot carries a brain deadline.
        Err(RemoveRefusal::BrainFenced(m)) => {
            Err(refuse(Code::FailedPrecondition, "brain_fenced", m))
        }
    }
}

#[allow(unused_variables)]
pub(super) async fn execute_3(
    host: &Host,
    frame: Command,
    arrived: tokio::time::Instant,
) -> Executed {
    let store = host.inner.store.clone();
    match frame {
        Command::SendInput {
            client_request_id,
            thread_id,
            text,
            mode,
            attachments,
            workspace_strategy,
            context_records,
            model_override,
            quoted_message,
            expected_pool_owner,
            ..
        } => {
            let typed_in = thread_id.clone();
            let (thread_id, context_records) =
                route_send_input(&host.roster_bots(), thread_id, context_records)?;
            let quoted_message =
                goat2_contracts::admit_quote(quoted_message, &text, &typed_in, &thread_id)
                    .map_err(|message| command_error(Reason::InvalidRequest, message))?;
            // A composer bot mention can redirect to a different physical chat.
            send_owner::check_send_owner(host, &thread_id, expected_pool_owner.as_deref())?;
            if let Some(bot) = crate::bot::registry::bot_of_thread(host, &thread_id)
                && bot.role == goat2_contracts::BotRole::Main
            {
                // Unreadable preferences (newer or corrupt file, deleted saved file) never block the main bot:
                // they cannot show a welcome in progress, and the web asks for a model before its first send.
                let prefs = host
                    .inner
                    .appearance
                    .read_preferences()
                    .inspect_err(|error| tracing::warn!(target: "goat2_host_core::core::commands", %error, "client preferences unreadable; main-bot send guard skipped"))
                    .ok();
                if prefs.is_some_and(|prefs| {
                    prefs.onboarding_started_at.is_some() || prefs.onboarding_completed_at.is_some()
                }) && crate::bot::registry::default_model_chosen_by_host(host, &bot)
                {
                    return Err(command_error(
                        Reason::NotAllowed,
                        "Choose a model for GOAT before sending your message.",
                    )
                    .into());
                }
            }
            // Bot model policy: a one-reply override is checked before anything is written; a
            // host with the policy off refuses it (never runs the thread's model in its place).
            if let Some(model_override) = &model_override {
                let card = store
                    .card(&thread_id)
                    .ok_or_else(|| command_error(Reason::ThreadNotFound, "thread not found"))?;
                use crate::bot::model_policy::{OverrideRefusal, admit_override, command_refusal};
                match admit_override(host, &card.engine.model_selection, model_override) {
                    Ok(()) => {}
                    Err(OverrideRefusal::Off) => {
                        return Err(command_error(
                            Reason::NotAvailable,
                            "this host does not run one-reply model overrides (bot model policy off)",
                        )
                        .into());
                    }
                    Err(OverrideRefusal::Invalid(why)) => {
                        return Err(command_error(Reason::InvalidRequest, why).into());
                    }
                    Err(OverrideRefusal::Unavailable(unavailable)) => {
                        return Err(Refused::passing_error(command_refusal(&unavailable)));
                    }
                }
            }
            if crate::bot::registry::bot_of_thread(host, &thread_id)
                .is_some_and(|b| b.archived_at.is_some())
            {
                return Err(command_error(
                    Reason::NotAllowed,
                    "this bot is archived; restore it before sending messages",
                )
                .into());
            }
            use goat2_host_kit::media_turn::validate_turn_content;
            let has_att = attachments.as_ref().is_some_and(|a| !a.is_empty());
            validate_turn_content(&text, has_att, !context_records.is_empty())
                .map_err(|msg| command_error(Reason::InvalidRequest, msg))?;
            // P5-W: a strategy on a send chooses the workspace of a thread that has none and
            // no message yet (v1 message.dispatch defer_start: the workspace is prepared before
            // the run this message starts, Orchestrator.ts:6321). GOAT 2's workspace belongs to
            // the thread, so a later send cannot change it (change_thread_workspace does).
            if let Some(strategy) = workspace_strategy {
                goat2_host_ports::mcp::remote_dispatch::reject_send_input_repo_source(&strategy)
                    .map_err(|msg| command_error(Reason::InvalidRequest, msg))?;
                let card = host
                    .inner
                    .store
                    .card(&thread_id)
                    .ok_or_else(|| command_error(Reason::ThreadNotFound, "thread not found"))?;
                let has_message = host
                    .inner
                    .store
                    .read_after(&thread_id, 0)
                    .map_err(store_error)?
                    .iter()
                    .any(|l| matches!(l.event, LogEvent::InputAccepted(_)));
                // A first send refused after its workspace was recorded (a hold, a fence) leaves
                // the workspace and no message: the same strategy again is that retry.
                let same_again = !has_message
                    && card.workspace.is_some()
                    && match crate::worktree::wiring::load_launch(
                        &host.inner.opts.data_dir,
                        &thread_id,
                    ) {
                        Ok(Some(launch)) => launch.strategy == strategy,
                        _ => {
                            card.workspace
                                == Some(crate::worktree::prepare::initial_workspace(
                                    std::path::Path::new(&card.engine.cwd),
                                    &strategy,
                                ))
                        }
                    };
                if (has_message || card.workspace.is_some()) && !same_again {
                    return Err(command_error(
                        Reason::NotAllowed,
                        "The workspace is chosen with a thread's first message; this thread already has one.",
                    )
                    .into());
                }
                if !same_again {
                    crate::worktree::wiring::record_workspace(host, &card, strategy)
                        .map_err(store_error)?;
                }
            }
            // (A refusal in here after the workspace was recorded is the case the same-strategy
            // retry above covers.)
            send_with_attachments(
                host,
                thread_id,
                text,
                mode,
                attachments.unwrap_or_default(),
                context_records,
                client_request_id,
                None,
                model_override,
                quoted_message,
                Some(crate::core::actor::UiSend {
                    expected_pool_owner,
                }),
            )
            .await
        }
        Command::BotExchangeList { thread_id, .. } => Ok(CommandValue {
            bot_exchanges: Some(Box::new(host.bot_runtime().exchanges(host, &thread_id))),
            ..CommandValue::default()
        }),
        Command::BotExchangeRead {
            thread_id,
            exchange_id,
            after,
            ..
        } => {
            let page = (host.bot_runtime())
                .exchange_page(host, &thread_id, &exchange_id, after.as_deref())
                .map_err(Refused::from)?;
            Ok(CommandValue {
                bot_exchange_page: Some(Box::new(page)),
                ..CommandValue::default()
            })
        }
        Command::BotExchangeAction {
            thread_id,
            exchange_id,
            action,
            revision,
            leg_id,
            ..
        } => {
            let exchange = (host.bot_runtime())
                .exchange_act(
                    host,
                    &thread_id,
                    &exchange_id,
                    action,
                    revision,
                    leg_id.as_deref(),
                )
                .await
                .map_err(Refused::from)?;
            Ok(CommandValue {
                bot_exchange: Some(Box::new(exchange)),
                ..CommandValue::default()
            })
        }
        Command::StopThread {
            thread_id,
            expected_run_id,
            ..
        } => {
            // Never deadlocks behind `begin_run -> session.start_turn` while holding
            // `command_lock`: a start in flight is stopped out of band (Host::stop_thread).
            let run_id = host
                .stop_run(&thread_id, true, expected_run_id.as_ref())
                .await?;
            Ok(CommandValue {
                run_id,
                ..thread_value(&thread_id)
            })
        }
        Command::StopHeldTurn {
            thread_id,
            native_turn_id,
            ..
        } => {
            let outcome = host.stop_held_turn(&thread_id, &native_turn_id).await?;
            Ok(CommandValue {
                stop_held_turn_outcome: Some(outcome),
                ..thread_value(&thread_id)
            })
        }
        Command::PersistenceControl {
            thread_id,
            action,
            expected_run_id,
            ..
        } => {
            let input_id = ask(host, &thread_id, |reply| Msg::PersistenceControl {
                action,
                expected: expected_run_id,
                reply,
            })
            .await?;
            Ok(CommandValue {
                input_id,
                ..thread_value(&thread_id)
            })
        }
        Command::GoalControl {
            thread_id, action, ..
        } => {
            let outcome = host.goal_control(&thread_id, action).await?;
            Ok(CommandValue {
                goal_control: Some(Box::new(outcome)),
                ..thread_value(&thread_id)
            })
        }
        // C5-12: each target fenced by its run; waits up to stop_agents_wait for the runs to end.
        Command::StopAgents {
            thread_id, targets, ..
        } => {
            let results = crate::core::stop_agents::stop_agents(host, &thread_id, targets).await?;
            Ok(CommandValue {
                stop_agents: Some(results),
                ..thread_value(&thread_id)
            })
        }
        Command::ResumeQueue {
            thread_id,
            expected_queue_revision,
            ..
        } => {
            if let Some(why) = queue_closed(host, &thread_id) {
                return Err(command_error(Reason::NotAllowed, why).into());
            }
            ask(host, &thread_id, |reply| Msg::HoldQueue {
                held: false,
                expected_queue_revision,
                reply,
            })
            .await?;
            Ok(queue_command_value(host, &thread_id))
        }
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}

/// Settings > Bots & Channels for another machine (`list_bots`): the applied roster on the owner.
/// Manual records retain their local profiles, including archived bots.
pub(super) fn list_bots_value(host: &Host) -> CommandValue {
    let bots = host.roster_bots();
    CommandValue {
        bots: Some(Box::new(bots)),
        ..CommandValue::default()
    }
}
