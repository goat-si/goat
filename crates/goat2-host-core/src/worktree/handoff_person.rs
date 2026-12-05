//! Finish a person's already-bound handoff with the normal setup and send policies.
use std::path::{Path, PathBuf};

use super::prepare::{PrepareExtras, PrepareRequest, SetupOutcome, run_deferred_setup};
use super::setup_script::{default_shell, resolve_setup_script_for_project};
use crate::api::{CommandError, Reason, WsHost, command_error};
use crate::core::Host;
use goat2_contracts::{
    ClientFrame, ContinuationPrompt, GitRefName, InputMode, ProjectText, ThreadCard,
    ThreadWorkspace, WorkspaceStrategy, WorktreeContinuationDelivery,
    WorktreeMcpContinuationStatus, WorktreeMcpContinuationStatusKnown as Continuation,
    WorktreeMcpHandoffResult, WorktreeMcpSetupScriptStatus,
    WorktreeMcpSetupScriptStatusKnown as Setup,
};

pub(crate) async fn finish(
    host: &Host,
    card: &ThreadCard,
    workspace: &ThreadWorkspace,
    started_from_origin: bool,
    run_setup_script: Option<bool>,
    continuation_prompt: Option<ContinuationPrompt>,
) -> Result<WorktreeMcpHandoffResult, CommandError> {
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
    let root = PathBuf::from(&workspace.root);
    let data_dir = &host.options().data_dir;
    let script = resolve_setup_script_for_project(data_dir, &root, Path::new(path));
    if run_setup_script != Some(false)
        && let Some(script) = &script
    {
        ProjectText::parse(&script.name).map_err(|_| invalid())?;
    }
    let setup = if run_setup_script == Some(false) {
        Setup::Skipped {
            script_name: None,
            terminal_id: None,
            detail: None,
        }
    } else if script.is_none() {
        Setup::NoScript {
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
            home: std::env::var_os("HOME").map(PathBuf::from),
            shell: default_shell(),
            extras: PrepareExtras::default(),
            resume: None,
            planned_branch: None,
        };
        match run_deferred_setup(Path::new(path), &req).await {
            Ok(SetupOutcome::NoScript) => Setup::NoScript {
                script_name: None,
                terminal_id: None,
                detail: None,
            },
            Ok(SetupOutcome::StartedInBackground { script_name }) => Setup::StartedInBackground {
                script_name: ProjectText::parse(&script_name).map_err(|_| invalid())?,
            },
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
                script_name: script
                    .as_ref()
                    .and_then(|s| ProjectText::parse(&s.name).ok()),
                terminal_id: None,
                detail: error.error,
            },
        }
    };
    let continuation = if let Some(prompt) = continuation_prompt {
        let id = format!("worktree-handoff-{}", uuid::Uuid::new_v4());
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
            model_override: None,
        }))
        .await
        {
            Ok(_) => Continuation::Scheduled {
                delivery: WorktreeContinuationDelivery::Queued,
                detail: None,
            },
            Err(error) => Continuation::Failed {
                delivery: None,
                detail: error.message,
            },
        }
    } else {
        Continuation::Skipped {
            delivery: None,
            detail: None,
        }
    };
    Ok(WorktreeMcpHandoffResult {
        worktree_path,
        branch,
        base_ref,
        started_from_origin,
        setup_script: WorktreeMcpSetupScriptStatus::Known(setup),
        continuation: WorktreeMcpContinuationStatus::Known(continuation),
        note: workspace.note.clone(),
        outside_managed_root: Some(!workspace.managed),
        repository: workspace.repository.clone(),
        same_repository: workspace.same_repository,
    })
}
