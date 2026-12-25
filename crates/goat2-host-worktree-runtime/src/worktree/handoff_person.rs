//! Finish a person's already-bound handoff with the normal setup and send policies.
use std::path::{Path, PathBuf};

use super::handoff_receipt::{Phase, Receipt};
use super::prepare::{PrepareExtras, PrepareRequest, SetupOutcome, run_deferred_setup};
use super::setup_script::default_shell;
use crate::api::{CommandError, Reason, WsHost, command_error};
use crate::core::Host;
use goat2_contracts::{
    ClientFrame, GitRefName, InputMode, ProjectText, ThreadCard, ThreadWorkspace,
    WorkspaceStrategy, WorktreeContinuationDelivery, WorktreeMcpContinuationStatus,
    WorktreeMcpContinuationStatusKnown as Continuation, WorktreeMcpHandoffResult,
    WorktreeMcpSetupScriptStatus, WorktreeMcpSetupScriptStatusKnown as Setup,
};

#[cfg(any(test, feature = "test-support"))]
pub mod test_hooks {
    use std::{
        collections::HashSet,
        path::{Path, PathBuf},
        sync::{Mutex, OnceLock},
    };
    static INTERRUPTS: OnceLock<Mutex<HashSet<(PathBuf, String)>>> = OnceLock::new();
    pub fn interrupt_once(data_dir: &Path, point: &str) {
        INTERRUPTS
            .get_or_init(Default::default)
            .lock()
            .unwrap()
            .insert((data_dir.to_owned(), point.to_owned()));
    }
    pub(super) fn take(data_dir: &Path, point: &str) -> bool {
        INTERRUPTS
            .get_or_init(Default::default)
            .lock()
            .unwrap()
            .remove(&(data_dir.to_owned(), point.to_owned()))
    }
}

pub(crate) fn check_interrupt(data_dir: &Path, point: &str) -> Result<(), Box<CommandError>> {
    #[cfg(any(test, feature = "test-support"))]
    if test_hooks::take(data_dir, point) {
        return Err(Box::new(command_error(
            Reason::UnknownOutcome,
            "Injected handoff interruption",
        )));
    }
    let _ = (data_dir, point);
    Ok(())
}

pub use goat2_host_core::worktree::handoff_person::HandoffOptions;

pub(crate) async fn finish(
    host: &Host,
    card: &ThreadCard,
    workspace: &ThreadWorkspace,
    started_from_origin: bool,
    options: HandoffOptions,
    receipt: &mut Receipt,
    marker: &str,
) -> Result<WorktreeMcpHandoffResult, CommandError> {
    let HandoffOptions {
        run_setup_script,
        continuation_prompt,
    } = options;
    let invalid = || {
        command_error(
            Reason::InvalidRequest,
            "Invalid bound worktree handoff workspace",
        )
    };
    let path = workspace.worktree_path.as_deref().ok_or_else(invalid)?;
    let worktree_path = ProjectText::parse(path).map_err(|_| invalid())?;
    let branch =
        GitRefName::parse(workspace.branch.as_deref().ok_or_else(invalid)?).ok_or_else(invalid)?;
    let base_ref = GitRefName::parse(workspace.base_ref.as_deref().ok_or_else(invalid)?)
        .ok_or_else(invalid)?;
    if continuation_prompt
        .as_ref()
        .is_some_and(|p| p.as_str().len() > goat2_contracts::limits::BLOB_THRESHOLD_BYTES)
    {
        return Err(command_error(
            Reason::PayloadTooLarge,
            "Continuation is larger than 64 KB",
        ));
    }
    let data_dir = &host.options().data_dir;
    if receipt.marker() != Some(marker) {
        return Err(command_error(
            Reason::UnknownOutcome,
            "Handoff receipt marker mismatch",
        ));
    }
    let save = |error: std::io::Error| {
        command_error(
            Reason::UnknownOutcome,
            format!("Could not persist handoff receipt: {error}"),
        )
    };
    let existing = receipt.phase().clone();
    let setup = match existing {
        Phase::Finished { result } => return Ok(result),
        Phase::SetupFinished {
            workspace: ref w,
            started_from_origin: s,
            setup,
        } if w == workspace && s == started_from_origin => setup,
        Phase::SetupRunning {
            workspace: ref w,
            started_from_origin: s,
        } if w == workspace && s == started_from_origin => {
            let setup = WorktreeMcpSetupScriptStatus::Known(Setup::Failed {
                script_name: None,
                terminal_id: None,
                detail:
                    "The previous setup outcome is unknown; it will not be run again automatically."
                        .into(),
            });
            receipt
                .transition(Phase::SetupFinished {
                    workspace: workspace.clone(),
                    started_from_origin,
                    setup: setup.clone(),
                })
                .map_err(save)?;
            setup
        }
        Phase::Bound {
            workspace: ref w,
            started_from_origin: s,
        } if w == workspace && s == started_from_origin => {
            receipt
                .transition(Phase::SetupRunning {
                    workspace: workspace.clone(),
                    started_from_origin,
                })
                .map_err(save)?;
            let root = PathBuf::from(&workspace.root);
            let setup = if run_setup_script == Some(false) {
                Setup::Skipped {
                    script_name: None,
                    terminal_id: None,
                    detail: None,
                }
            } else {
                let req = PrepareRequest {
                    project_title: String::new(),
                    project_root: root,
                    strategy: WorkspaceStrategy::Root { branch: None },
                    default_dir: data_dir.join("worktrees"),
                    worktrees_directory: String::new(),
                    home: goat2_engine_api::home::home_dir(),
                    shell: default_shell(),
                    extras: PrepareExtras::default(),
                    resume: None,
                    planned_branch: None,
                };
                match run_deferred_setup(Path::new(path), &req).await {
                    Ok(SetupOutcome::Skipped) => Setup::Skipped {
                        script_name: None,
                        terminal_id: None,
                        detail: None,
                    },
                    Ok(SetupOutcome::NoScript) => Setup::NoScript {
                        script_name: None,
                        terminal_id: None,
                        detail: None,
                    },
                    Ok(SetupOutcome::StartedInBackground { script_name }) => {
                        Setup::StartedInBackground {
                            script_name: ProjectText::parse(&script_name).map_err(|_| invalid())?,
                        }
                    }
                    Ok(SetupOutcome::Completed {
                        script_name,
                        exit_code,
                        output_tail,
                    }) => Setup::Completed {
                        script_name: ProjectText::parse(&script_name).map_err(|_| invalid())?,
                        exit_code,
                        output_tail,
                    },
                    Err(error) => Setup::Failed {
                        script_name: error
                            .setup_script_approval
                            .as_ref()
                            .and_then(|approval| ProjectText::parse(&approval.name).ok()),
                        terminal_id: None,
                        detail: error.error,
                    },
                }
            };
            check_interrupt(data_dir, "after_setup").map_err(|e| *e)?;
            let setup = WorktreeMcpSetupScriptStatus::Known(setup);
            receipt
                .transition(Phase::SetupFinished {
                    workspace: workspace.clone(),
                    started_from_origin,
                    setup: setup.clone(),
                })
                .map_err(save)?;
            setup
        }
        _ => {
            return Err(command_error(
                Reason::UnknownOutcome,
                "Handoff receipt is not bound to this workspace",
            ));
        }
    };
    let continuation = if let Some(prompt) = continuation_prompt {
        let id = format!("worktree-handoff-{marker}");
        let lines = host.store().read_after(&card.id, 0).map_err(|_| {
            command_error(
                Reason::UnknownOutcome,
                "Could not inspect the thread log for the continuation",
            )
        })?;
        let mut matching = lines.iter().filter_map(|line| match &line.event {
            goat2_contracts::LogEvent::InputAccepted(input) if input.client_request_id == id => {
                Some(input)
            }
            _ => None,
        });
        let prior = matching.next();
        if matching.next().is_some() {
            return Err(command_error(
                Reason::UnknownOutcome,
                "Multiple inputs use the handoff continuation key",
            ));
        }
        if let Some(input) = prior {
            if input.text != prompt.as_str()
                || input.mode != InputMode::Followup
                || !matches!(input.from, goat2_contracts::InputSource::User)
                || !input.attachments.is_empty()
                || !input.context_records.is_empty()
                || input.model_override.is_some()
                || input.quoted_message.is_some()
                || input.created_by.is_some()
                || input.sender_thread_id.is_some()
                || input.creation_source.is_some()
                || input.kind.is_some()
                || input.source.is_some()
                || input.request_hash.is_some()
            {
                return Err(command_error(
                    Reason::UnknownOutcome,
                    "Handoff continuation key belongs to another input",
                ));
            }
            check_interrupt(data_dir, "after_send").map_err(|e| *e)?;
            Continuation::Scheduled {
                delivery: WorktreeContinuationDelivery::Queued,
                detail: None,
            }
        } else {
            match Box::pin(host.command(ClientFrame::SendInput {
                req_id: id.clone(),
                client_request_id: id,
                thread_id: card.id.clone(),
                machine: None,
                text: prompt.as_str().to_owned(),
                mode: InputMode::Followup,
                attachments: None,
                workspace_strategy: None,
                context_records: None,
                expected_pool_owner: None,
                model_override: None,
                quoted_message: None,
            }))
            .await
            {
                Ok(_) => {
                    check_interrupt(data_dir, "after_send").map_err(|e| *e)?;
                    Continuation::Scheduled {
                        delivery: WorktreeContinuationDelivery::Queued,
                        detail: None,
                    }
                }
                Err(error)
                    if matches!(
                        error.code,
                        goat2_contracts::AgentSurfaceErrorCode::UnknownOutcome
                            | goat2_contracts::AgentSurfaceErrorCode::Internal
                            | goat2_contracts::AgentSurfaceErrorCode::Unavailable
                            | goat2_contracts::AgentSurfaceErrorCode::Timeout
                            | goat2_contracts::AgentSurfaceErrorCode::Cancelled
                    ) =>
                {
                    return Err(error);
                }
                Err(error) => Continuation::Failed {
                    delivery: None,
                    detail: error.message,
                },
            }
        }
    } else {
        Continuation::Skipped {
            delivery: None,
            detail: None,
        }
    };
    let result = WorktreeMcpHandoffResult {
        worktree_path,
        branch,
        base_ref,
        started_from_origin,
        setup_script: setup,
        continuation: WorktreeMcpContinuationStatus::Known(continuation),
        note: workspace.note.clone(),
        outside_managed_root: Some(!workspace.managed),
        repository: workspace.repository.clone(),
        same_repository: workspace.same_repository,
    };
    receipt
        .transition(Phase::Finished {
            result: result.clone(),
        })
        .map_err(save)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interruption_is_scoped_and_consumed_once() {
        let a = Path::new("/handoff-test-a");
        let b = Path::new("/handoff-test-b");
        test_hooks::interrupt_once(a, "after_send");
        assert!(check_interrupt(b, "after_send").is_ok());
        assert!(check_interrupt(a, "after_bind").is_ok());
        assert!(check_interrupt(a, "after_send").is_err());
        assert!(check_interrupt(a, "after_send").is_ok());
    }
}
