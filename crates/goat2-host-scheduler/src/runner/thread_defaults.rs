//! Defaults for a scheduled firing: the folder, model and runtime mode of a fresh thread, and the
//! folder and runtime mode a gate script or team routine runs with (moved out of
//! runner/dispatch.rs to keep that file under the file-size ratchet).

use super::*;

/// How long something that comes again waits while macOS asks a person about its program.
pub(crate) const HELD_RETRY_MS: i64 = if cfg!(test) { 5 } else { 30_000 };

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

/// The instances whose programs a firing of this task starts.
fn started_by(host: &Host, task: &TaskRecord) -> Vec<goat2_contracts::ProviderInstanceId> {
    let of_thread = |thread: &ThreadId| {
        // With the policy on, a bot has another model for the time when its own cannot run.
        let has_another = crate::bot::model_policy::enabled(host)
            && crate::bot::registry::bot_of_thread(host, thread).is_some();
        let card = host.store().card(thread).filter(|_| !has_another)?;
        Some(card.engine.provider_instance_id)
    };
    let data_dir = &host.options().data_dir;
    let team = crate::team_routines::resolve_team_routine_from_prompt(data_dir, &task.prompt);
    if let Ok(Some(team)) = team {
        let bots = team.steps.iter().filter_map(|step| step.bot(host));
        return bots
            .filter_map(|bot| of_thread(&bot.session_thread_id))
            .collect();
    }
    let one = match &task.bound_thread_id {
        Some(bound) => of_thread(&ThreadId::new(bound.clone())),
        // A new thread without a model fails later, and says why.
        None => resolve_new_thread_defaults(host, task)
            .ok()
            .map(|(_, selection, ..)| selection.instance_id),
    };
    one.into_iter().collect()
}

impl Runner {
    /// Waits, for a while, until the first check of the providers is in.
    pub(super) async fn know_providers(
        &self,
        host: &Host,
        task: &TaskRecord,
        automatic: bool,
    ) -> Result<(), ScheduleError> {
        if host
            .provider_registry()
            .current()
            .as_deref()
            .is_none_or(|l| !goat2_host_core::providers::list_settled(l))
        {
            let _ = host
                .providers_ready(goat2_host_core::providers::FIRST_LIST_WAIT)
                .await;
            // The wait is long enough for the end to come or a later start to be set.
            self.check_still_runs(
                &self.store().lock().unwrap_or_else(|p| p.into_inner()),
                task,
                automatic,
            )?;
        }
        Ok(())
    }

    /// Refuses a firing that no person starts while macOS asks one about a program of it. Its run would wait for the answer.
    pub(super) async fn refuse_held(
        &self,
        host: &Host,
        task: &TaskRecord,
        now_ms: i64,
        automatic: bool,
    ) -> Result<(), ScheduleError> {
        if task.bound_thread_id.is_none() {
            // A new thread may get its model from the list.
            self.know_providers(host, task, automatic).await?;
        }
        let mut refusal = None;
        for id in started_by(host, task) {
            let not_held = host.provider_registry().check_not_held(id.as_str()).await;
            refusal = not_held.err();
            if refusal.is_some() {
                break;
            }
        }
        let Some(refusal) = refusal else {
            return Ok(());
        };
        let why = refusal.message;
        let last_error = task.last_run.as_ref().and_then(|last| last.error.as_ref());
        let is_known = last_error == Some(&why);
        let mut is_news = false;
        let mut store = self.store().lock().unwrap_or_else(|p| p.into_inner());
        if !is_known {
            let failed_run = LastRunRecord {
                // The id of a delivery or an event stands for its run, which is still to come.
                firing_id: crate::util::new_id("fire"),
                run_id: None,
                thread_id: task.bound_thread_id.clone(),
                status: "failed".to_owned(),
                dispatch_status: "failed".to_owned(),
                requested_at: format_rfc3339_ms(now_ms),
                dispatched_at: None,
                completed_at: Some(format_rfc3339_ms(self.now_ms())),
                error: Some(why.clone()),
                notification_suppressed: None,
                nothing_to_do: None,
            };
            // An open question is no fault of the routine, so it does not count toward the ten failures that switch one off.
            let stored = store.record_uncounted_failure(&task.id, now_ms, failed_run, &why);
            let runs = stored.ok().flatten().map(|task| task.recent_runs);
            is_news = runs.is_none_or(|runs| quiet::is_first_failed_start(&runs));
        }
        if automatic {
            let fired_with = (&task.schedule, &task.timing);
            quiet::apply_failure_backoff(&mut store, &task.id, self.now_ms(), fired_with);
        }
        drop(store);
        if automatic
            && is_news
            && let Some(thread) = &task.bound_thread_id
        {
            let end = RoutineEnd {
                title: &task.title,
                run_id: None,
                result: Err(&why),
                important_updates: false,
            };
            super::watch::ring_routine(host, &ThreadId::new(thread.clone()), end);
        }
        Err(ScheduleError::Held(why))
    }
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
