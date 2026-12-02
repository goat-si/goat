use goat2_contracts::ThreadId;

use crate::api::{Command, CommandValue, Reason, command_error};
use crate::core::Host;

use super::dedupe::{Executed, Refused};

fn schedule_command_error(
    error: crate::scheduled_tasks::ScheduleError,
) -> crate::api::CommandError {
    use crate::scheduled_tasks::ScheduleError;
    match error {
        ScheduleError::NotFound(msg) => command_error(Reason::ScheduledTaskNotFound, msg),
        ScheduleError::InvalidRequest(msg) => command_error(Reason::InvalidRequest, msg),
        ScheduleError::PermissionDenied(msg) => command_error(Reason::NotAllowed, msg),
        ScheduleError::Conflict(msg) => command_error(Reason::ScheduledTaskBusy, msg),
        ScheduleError::Internal(msg) => command_error(Reason::Internal, msg),
    }
}

fn validate_ws_schedule(schedule: &goat2_contracts::ScheduledTaskSchedule) -> Result<(), String> {
    use crate::mcp::schedule::{MIN_INTERVAL_MS, validate_time_of_day};
    use goat2_contracts::ScheduledTaskSchedule;
    match schedule {
        ScheduledTaskSchedule::Interval { every_ms } => {
            if *every_ms < MIN_INTERVAL_MS {
                return Err(format!(
                    "schedule.everyMs must be at least {MIN_INTERVAL_MS} (1 minute)"
                ));
            }
            Ok(())
        }
        ScheduledTaskSchedule::FixedTime {
            time_of_day,
            weekdays,
        } => {
            validate_time_of_day(time_of_day)?;
            if let Some(days) = weekdays {
                if days.is_empty() || days.len() > 7 {
                    return Err("schedule.weekdays must contain between 1 and 7 days".into());
                }
                let mut seen = [false; 7];
                for &d in days {
                    if d > 6 {
                        return Err("schedule.weekdays entries must be integers in 0..=6".into());
                    }
                    if seen[d as usize] {
                        return Err("schedule.weekdays must not contain duplicate days".into());
                    }
                    seen[d as usize] = true;
                }
            }
            Ok(())
        }
        ScheduledTaskSchedule::Webhook { .. } => Ok(()),
    }
}

pub(super) async fn execute_12(host: &Host, frame: Command) -> Executed {
    use crate::mcp::schedule::{
        MAX_ID_UTF16, validate_nonblank_bounded, validate_prompt, validate_title,
    };
    let svc = &host.inner.scheduled_tasks;
    match frame {
        Command::ListScheduledTasks { project_id, .. } => {
            if let Some(pid) = project_id.as_deref()
                && let Err(msg) = validate_nonblank_bounded("projectId", pid, MAX_ID_UTF16)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            let filter = project_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let tasks = svc
                .list_tasks(filter)
                .map_err(|e| Refused::from(schedule_command_error(e)))?;
            Ok(CommandValue {
                scheduled_tasks: Some(tasks.into_iter().map(Into::into).collect()),
                ..CommandValue::default()
            })
        }
        Command::CreateScheduledTask {
            project_id,
            title,
            prompt,
            schedule,
            notification_policy,
            enabled,
            bound_thread_id,
            fresh_session,
            ..
        } => {
            if fresh_session == Some(true) {
                return Err(command_error(
                    Reason::NotAvailable,
                    "freshSession is not available yet; omit boundThreadId for a fresh thread per run",
                )
                .into());
            }
            if let Err(msg) = validate_prompt(&prompt) {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            if let Some(t) = title.as_deref()
                && let Err(msg) = validate_title(t)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            if let Some(pid) = project_id.as_deref()
                && let Err(msg) = validate_nonblank_bounded("projectId", pid, MAX_ID_UTF16)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            if let Some(tid) = bound_thread_id.as_deref()
                && let Err(msg) = validate_nonblank_bounded("boundThreadId", tid, MAX_ID_UTF16)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            if let Err(msg) = validate_ws_schedule(&schedule) {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            let stored_schedule: crate::scheduled_tasks::StoredSchedule = schedule.into();
            if stored_schedule.is_webhook() {
                return Err(command_error(
                    Reason::NotAvailable,
                    "webhook scheduled tasks are not available yet; use interval or fixed_time schedules",
                )
                .into());
            }
            let explicit_project_id = project_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let resolved_bound = bound_thread_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let bound_card = match resolved_bound.as_deref() {
                Some(tid) => match host.inner.store.card(&ThreadId::new(tid.to_owned())) {
                    Some(card) => Some(card),
                    None => {
                        return Err(command_error(
                            Reason::ThreadNotFound,
                            format!("bound thread '{tid}' not found"),
                        )
                        .into());
                    }
                },
                None => None,
            };
            let resolved_project_id = if let Some(card) = bound_card.as_ref() {
                let bound_project = card
                    .project_id
                    .as_ref()
                    .map(|p| p.as_str().to_owned())
                    .unwrap_or_else(|| "default".to_owned());
                if let Some(explicit) = explicit_project_id.as_deref()
                    && explicit != bound_project
                {
                    return Err(command_error(
                        Reason::InvalidRequest,
                        "boundThreadId belongs to a different project than projectId",
                    )
                    .into());
                }
                bound_project
            } else {
                explicit_project_id.unwrap_or_else(|| "default".to_owned())
            };
            let resolved_title = title
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| crate::scheduled_tasks::derive_schedule_title(&prompt));
            let (creator_model_selection, creator_runtime_mode, creator_cwd) = bound_card
                .map(|c| {
                    (
                        Some(c.engine.model_selection),
                        Some(c.engine.runtime_mode),
                        Some(c.engine.cwd),
                    )
                })
                .unwrap_or((None, None, None));
            let req = crate::scheduled_tasks::CreateTaskRequest {
                project_id: resolved_project_id,
                title: resolved_title,
                prompt,
                enabled: enabled.unwrap_or(true),
                bound_thread_id: resolved_bound,
                fresh_session: false,
                schedule: stored_schedule,
                notification_policy: notification_policy
                    .map(Into::into)
                    .unwrap_or(crate::scheduled_tasks::StoredNotificationPolicy::AllRuns),
                webhook_secret: None,
                webhook_signature_secret_ref: None,
                creator_model_selection,
                creator_runtime_mode,
                creator_cwd,
            };
            let view = svc
                .create_task(req)
                .map_err(|e| Refused::from(schedule_command_error(e)))?;
            Ok(CommandValue {
                scheduled_task: Some(Box::new(view.into())),
                ..CommandValue::default()
            })
        }
        Command::UpdateScheduledTask {
            scheduled_task_id,
            title,
            prompt,
            schedule,
            notification_policy,
            enabled,
            bound_thread_id,
            fresh_session,
            ..
        } => {
            if let Err(msg) =
                validate_nonblank_bounded("scheduledTaskId", &scheduled_task_id, MAX_ID_UTF16)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            if fresh_session == Some(true) {
                return Err(command_error(
                    Reason::NotAvailable,
                    "freshSession is not available yet; unbind boundThreadId for a fresh thread per run",
                )
                .into());
            }
            if let Some(p) = prompt.as_deref()
                && let Err(msg) = validate_prompt(p)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            if let Some(t) = title.as_deref()
                && let Err(msg) = validate_title(t)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            if let Some(sched) = schedule.as_ref()
                && let Err(msg) = validate_ws_schedule(sched)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            let stored_schedule = schedule.map(crate::scheduled_tasks::StoredSchedule::from);
            if stored_schedule
                .as_ref()
                .is_some_and(crate::scheduled_tasks::StoredSchedule::is_webhook)
            {
                return Err(command_error(
                    Reason::NotAvailable,
                    "webhook scheduled tasks are not available yet; use interval or fixed_time schedules",
                )
                .into());
            }
            if let Some(tid) = bound_thread_id.as_ref().and_then(|o| o.as_deref()) {
                if let Err(msg) = validate_nonblank_bounded("boundThreadId", tid, MAX_ID_UTF16) {
                    return Err(command_error(Reason::InvalidRequest, msg).into());
                }
                let trimmed_tid = tid.trim();
                let Some(card) = host
                    .inner
                    .store
                    .card(&ThreadId::new(trimmed_tid.to_owned()))
                else {
                    return Err(command_error(
                        Reason::ThreadNotFound,
                        format!("bound thread '{trimmed_tid}' not found"),
                    )
                    .into());
                };
                if let Ok(Some(existing)) = svc.get_task(&scheduled_task_id) {
                    let bound_project = card
                        .project_id
                        .as_ref()
                        .map(|p| p.as_str())
                        .unwrap_or("default");
                    if existing.project_id != bound_project {
                        return Err(command_error(
                            Reason::InvalidRequest,
                            "boundThreadId belongs to a different project than the scheduled task",
                        )
                        .into());
                    }
                }
            }
            let req = crate::scheduled_tasks::UpdateTaskRequest {
                id: scheduled_task_id,
                caller_project_id: None,
                title,
                prompt,
                enabled,
                bound_thread_id,
                fresh_session,
                schedule: stored_schedule,
                notification_policy: notification_policy.map(Into::into),
                ..Default::default()
            };
            let view = svc
                .update_task(req)
                .map_err(|e| Refused::from(schedule_command_error(e)))?;
            Ok(CommandValue {
                scheduled_task: Some(Box::new(view.into())),
                ..CommandValue::default()
            })
        }
        Command::DeleteScheduledTask {
            scheduled_task_id, ..
        } => {
            if let Err(msg) =
                validate_nonblank_bounded("scheduledTaskId", &scheduled_task_id, MAX_ID_UTF16)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            let deleted = svc
                .delete_task(&scheduled_task_id, None)
                .map_err(|e| Refused::from(schedule_command_error(e)))?;
            if !deleted {
                return Err(command_error(
                    Reason::ScheduledTaskNotFound,
                    format!("scheduled task '{scheduled_task_id}' not found"),
                )
                .into());
            }
            Ok(CommandValue {
                scheduled_task_deleted: Some(true),
                ..CommandValue::default()
            })
        }
        Command::RunScheduledTask {
            scheduled_task_id, ..
        } => {
            if let Err(msg) =
                validate_nonblank_bounded("scheduledTaskId", &scheduled_task_id, MAX_ID_UTF16)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            let outcome = svc
                .run_now(host, &scheduled_task_id, None)
                .await
                .map_err(|e| Refused::from(schedule_command_error(e)))?;
            Ok(CommandValue {
                scheduled_task_run: Some(Box::new(outcome.into())),
                ..CommandValue::default()
            })
        }
        _ => Err(command_error(Reason::InvalidRequest, "unexpected scheduled task command").into()),
    }
}
