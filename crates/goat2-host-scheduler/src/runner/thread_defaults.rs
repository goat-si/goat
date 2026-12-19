//! Defaults for a scheduled firing: the folder, model and runtime mode of a fresh thread, and the
//! folder and runtime mode a gate script or team routine runs with (moved out of
//! runner/dispatch.rs to keep that file under the file-size ratchet).

use super::*;

pub(crate) fn resolve_new_thread_defaults(
    host: &Host,
    task: &TaskRecord,
) -> Result<
    (
        String,
        ModelSelection,
        goat2_contracts::RuntimeMode,
        Option<ProjectId>,
    ),
    ScheduleError,
> {
    let project_id_opt = if !task.project_id.trim().is_empty() && task.project_id != "default" {
        Some(ProjectId::new(task.project_id.clone()))
    } else {
        None
    };

    let project = project_id_opt.as_ref().and_then(|pid| {
        host.forge_state()
            .projects()
            .as_ref()
            .ok()
            .and_then(|projects| projects.get(pid, false))
    });

    let cwd = task
        .creator_cwd
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            project
                .as_ref()
                .map(|p| p.workspace_root.as_str().to_owned())
        })
        .unwrap_or_else(|| host.options().default_cwd.clone());

    let catalog = host.provider_registry().current();
    let provider_ok = |id: &str, reject_disabled: bool| -> bool {
        if let Some(list) = catalog.as_ref() {
            return list
                .iter()
                .find(|e| e.instance_id.as_str() == id)
                .is_some_and(|e| {
                    e.enabled
                        && (!reject_disabled
                            || e.probe.status != goat2_contracts::ServerProviderState::Disabled)
                });
        }
        host.provider_registry()
            .instance(id)
            .is_some_and(|i| i.enabled)
    };

    let model_selection = task
        .creator_model_selection
        .clone()
        .filter(|sel| provider_ok(sel.instance_id.as_str(), false))
        .or_else(|| {
            project
                .and_then(|p| p.default_model_selection)
                .filter(|sel| provider_ok(sel.instance_id.as_str(), false))
        })
        .or_else(|| {
            catalog
                .as_deref()
                .and_then(crate::bot::models::best_provider_selection)
        })
        .or_else(|| {
            host.bots_snapshot()
                .into_iter()
                .find(|b| b.role == BotRole::Main)
                .map(|b| b.default_model_selection)
                .filter(|sel| provider_ok(sel.instance_id.as_str(), true))
        })
        .ok_or_else(|| {
            ScheduleError::InvalidRequest(
                "no enabled provider configured for scheduled task".to_owned(),
            )
        })?;

    let runtime_mode = task
        .creator_runtime_mode
        .clone()
        .unwrap_or(DEFAULT_RUNTIME_MODE);

    Ok((
        cwd,
        model_selection.without_persistence(),
        runtime_mode,
        project_id_opt,
    ))
}

pub(crate) fn resolve_gate_context(
    host: &Host,
    task: &TaskRecord,
) -> (String, goat2_contracts::RuntimeMode) {
    let bound_card = task
        .bound_thread_id
        .as_deref()
        .and_then(|id| host.store().card(&ThreadId::new(id.to_owned())));
    let project_cwd = if !task.project_id.trim().is_empty() && task.project_id != "default" {
        host.forge_state()
            .projects()
            .as_ref()
            .ok()
            .and_then(|projects| projects.get(&ProjectId::new(task.project_id.clone()), false))
            .map(|p| p.workspace_root.as_str().to_owned())
    } else {
        None
    };
    let cwd = bound_card
        .as_ref()
        .map(|c| c.resolved_cwd().to_owned())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| task.creator_cwd.clone().filter(|s| !s.trim().is_empty()))
        .or(project_cwd)
        .unwrap_or_else(|| host.options().default_cwd.clone());
    let mode = bound_card
        .as_ref()
        .map(|c| c.engine.runtime_mode.clone())
        .or_else(|| task.creator_runtime_mode.clone())
        .unwrap_or(goat2_contracts::RuntimeMode::ApprovalRequired);
    (cwd, mode)
}
