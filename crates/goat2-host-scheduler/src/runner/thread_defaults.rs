//! Defaults for a scheduled firing: the folder, model and runtime mode of a fresh thread, and the
//! folder and runtime mode a gate script or team routine runs with (moved out of
//! runner/dispatch.rs to keep that file under the file-size ratchet).

use super::*;

/// The task's registered project, and the folder its unbound runs and its gate start in: the stored
/// folder, else the project's own, else this host's default. A task stored before #7236 may hold the
/// folder of a thread of another project: when another project holds it, the project's own wins.
/// Refused when the project's folder cannot be known, so nothing runs in the host's default instead.
fn task_project_and_folder(
    host: &Host,
    task: &TaskRecord,
) -> Result<(Option<goat2_contracts::Project>, String), ScheduleError> {
    let named = !task.project_id.trim().is_empty() && task.project_id != "default";
    let projects = match host.forge_state().projects() {
        Ok(projects) => Some(projects).filter(|_| named),
        Err(why) if named => {
            return Err(ScheduleError::Internal(format!(
                "projects unavailable: {why}"
            )));
        }
        Err(_) => None,
    };
    let known = projects.and_then(|all| all.get(&ProjectId::new(task.project_id.clone()), true));
    let deleted = known.as_ref().is_some_and(|p| p.deleted_at.is_some());
    let project = known.filter(|_| !deleted);
    let stored = task.creator_cwd.as_deref().filter(|cwd| {
        let elsewhere = || {
            let holder = projects.and_then(|all| all.containing(cwd));
            (project.as_ref().zip(holder)).is_some_and(|(own, holder)| own.id != holder.id)
        };
        !cwd.trim().is_empty() && (task.creator_project_id.is_some() || !elsewhere())
    });
    let cwd = match (stored, &project) {
        (Some(cwd), _) => cwd.to_owned(),
        (None, Some(project)) => project.workspace_root.as_str().to_owned(),
        (None, None) if deleted => {
            return Err(ScheduleError::InvalidRequest(
                "the project of this scheduled task was deleted".to_owned(),
            ));
        }
        (None, None) => host.options().default_cwd.clone(),
    };
    Ok((project, cwd))
}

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

    let (project, cwd) = task_project_and_folder(host, task)?;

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

    // L4-P2-04: Respect per-host, per-provider `autoSwitchAccount` opt-out for scheduled tasks:
    // if the task or project pinned a provider instance whose provider explicitly opted out of
    // automatic account switching, never silently fall through to a sibling account of the same
    // provider (cross-provider fallback remains unaffected).
    let explicit_sel = task.creator_model_selection.as_ref().or_else(|| {
        project
            .as_ref()
            .and_then(|p| p.default_model_selection.as_ref())
    });
    let blocked_same_provider_opt_out = explicit_sel.and_then(|pinned| {
        let pinned_id = pinned.instance_id.as_str();
        if provider_ok(pinned_id, false) {
            return None;
        }
        let own = host.provider_registry().instance(pinned_id)?;
        let opted_out = host.provider_registry().is_provider_auto_switch_opted_out(
            &own.driver,
            own.acp_agent_id.as_deref(),
            Some(pinned_id),
        );
        opted_out.then_some((pinned_id.to_owned(), own.driver, own.acp_agent_id))
    });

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

    if let Some((pinned_id, pinned_driver, pinned_agent)) = &blocked_same_provider_opt_out
        && model_selection.instance_id.as_str() != pinned_id.as_str()
        && let Some(chosen_inst) = host
            .provider_registry()
            .instance(model_selection.instance_id.as_str())
        && chosen_inst.driver == *pinned_driver
        && (chosen_inst.driver != "acpRegistry" || chosen_inst.acp_agent_id == *pinned_agent)
    {
        return Err(ScheduleError::InvalidRequest(format!(
            "provider account {pinned_id} is unavailable and autoSwitchAccount is turned off for this provider"
        )));
    }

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
) -> Result<(String, goat2_contracts::RuntimeMode), ScheduleError> {
    let bound_card = task
        .bound_thread_id
        .as_deref()
        .and_then(|id| host.store().card(&ThreadId::new(id.to_owned())));
    let cwd = bound_card
        .as_ref()
        .map(|c| c.resolved_cwd().to_owned())
        .filter(|s| !s.trim().is_empty());
    let cwd = match cwd {
        Some(cwd) => cwd,
        None => task_project_and_folder(host, task)?.1,
    };
    let mode = bound_card
        .as_ref()
        .map(|c| c.engine.runtime_mode.clone())
        .or_else(|| task.creator_runtime_mode.clone())
        .unwrap_or(goat2_contracts::RuntimeMode::ApprovalRequired);
    Ok((cwd, mode))
}
