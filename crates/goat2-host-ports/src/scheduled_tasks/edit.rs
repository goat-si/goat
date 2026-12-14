//! The host-free half of the scheduled task service's create and update calls: request
//! validation and the next stored record. Moved out of goat2-host-core's
//! scheduled_tasks/runner.rs (host-core extraction Wave F); the service there keeps the store
//! lock, the write and the ticker wake-up.

use super::{
    CreateTaskRequest, GATE_SCRIPT_MAX_CHARS, LastRunStatus, MAX_GATE_TIMEOUT_MS,
    MIN_GATE_TIMEOUT_MS, ScheduleError, StoredNotificationPolicy, StoredSchedule, StoredTiming,
    TaskRecord, UpdateTaskRequest, compute_next_run_for, digest_webhook_secret,
};

pub fn normalize_gate_script(raw: Option<String>) -> Result<Option<String>, ScheduleError> {
    let Some(script) = raw else {
        return Ok(None);
    };
    let trimmed = script.trim();
    if trimmed.is_empty() {
        return Err(ScheduleError::InvalidRequest(
            "gateScript must be non-empty when provided".to_owned(),
        ));
    }
    if trimmed.contains('\0') {
        return Err(ScheduleError::InvalidRequest(
            "gateScript must not contain NUL bytes".to_owned(),
        ));
    }
    if trimmed.chars().count() > GATE_SCRIPT_MAX_CHARS {
        return Err(ScheduleError::InvalidRequest(format!(
            "gateScript must be at most {GATE_SCRIPT_MAX_CHARS} characters"
        )));
    }
    Ok(Some(trimmed.to_owned()))
}

pub fn normalize_gate_timeout_ms(raw: Option<u64>) -> Result<Option<u64>, ScheduleError> {
    let Some(ms) = raw else {
        return Ok(None);
    };
    if !(MIN_GATE_TIMEOUT_MS..=MAX_GATE_TIMEOUT_MS).contains(&ms) {
        return Err(ScheduleError::InvalidRequest(format!(
            "gateTimeoutMs must be between {MIN_GATE_TIMEOUT_MS} and {MAX_GATE_TIMEOUT_MS}"
        )));
    }
    Ok(Some(ms))
}

/// The record a valid schedule.create request stores (a fresh id, no runs yet). The clock is read
/// once, after the request was validated.
pub fn new_task_record(
    req: CreateTaskRequest,
    now_ms: impl FnOnce() -> i64,
) -> Result<TaskRecord, ScheduleError> {
    let project_id = req.project_id.trim();
    if project_id.is_empty() {
        return Err(ScheduleError::InvalidRequest(
            "projectId must be non-empty".to_owned(),
        ));
    }
    let title = req.title.trim();
    if title.is_empty() {
        return Err(ScheduleError::InvalidRequest(
            "title must be non-empty".to_owned(),
        ));
    }
    let prompt = req.prompt.trim();
    if prompt.is_empty() {
        return Err(ScheduleError::InvalidRequest(
            "prompt must be non-empty".to_owned(),
        ));
    }

    let bound_thread_id = req
        .bound_thread_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    if req.notification_policy == StoredNotificationPolicy::ImportantUpdates
        && bound_thread_id.is_none()
        && !req.fresh_session
    {
        return Err(ScheduleError::InvalidRequest(
            "notificationPolicy 'important_updates' requires a boundThreadId or freshSession"
                .to_owned(),
        ));
    }

    let mut schedule = req.schedule.validate_and_normalize()?;
    let is_webhook = schedule.is_webhook();

    let (webhook_token, webhook_secret_digest, webhook_signature_secret_ref) = if is_webhook {
        let token = goat2_host_kit::util::new_token();
        let secret_digest = req
            .webhook_secret
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(digest_webhook_secret);
        let mut secret_ref = req
            .webhook_signature_secret_ref
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        if let Some(sig) = schedule.webhook_signature_mut() {
            if let Some(ref_val) = &secret_ref {
                sig.secret_ref = Some(ref_val.clone());
            } else if let Some(sig_ref) = sig
                .secret_ref
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                secret_ref = Some(sig_ref.to_owned());
                sig.secret_ref = secret_ref.clone();
            } else {
                sig.secret_ref = None;
            }
            if secret_digest.is_some() || secret_ref.is_some() {
                sig.secret_set = true;
            }
        }

        (Some(token), secret_digest, secret_ref)
    } else {
        (None, None, None)
    };

    let gate_script = normalize_gate_script(req.gate_script)?;
    let gate_timeout_ms = normalize_gate_timeout_ms(req.gate_timeout_ms)?;
    let now_ms = now_ms();
    let id = goat2_host_kit::util::new_id("sched");
    let timing = StoredTiming::default();
    let next_run_at_ms = if req.enabled {
        compute_next_run_for(&id, &schedule, &timing, now_ms)
    } else {
        None
    };

    let record = TaskRecord {
        id,
        project_id: project_id.to_owned(),
        title: title.to_owned(),
        prompt: prompt.to_owned(),
        enabled: req.enabled,
        bound_thread_id,
        fresh_session: req.fresh_session,
        schedule,
        notification_policy: req.notification_policy,
        next_run_at_ms,
        last_run_status: LastRunStatus::Never,
        last_run: None,
        recent_runs: Vec::new(),
        last_run_error: None,
        run_count: 0,
        last_run_at_ms: None,
        webhook_token,
        webhook_secret_digest,
        webhook_signature_secret_ref,
        creator_model_selection: req.creator_model_selection.map(|s| s.without_persistence()),
        creator_runtime_mode: req.creator_runtime_mode,
        creator_cwd: req
            .creator_cwd
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        gate_script,
        gate_timeout_ms,
        timing,
        created_at_ms: now_ms,
        updated_at_ms: now_ms,
    };

    Ok(record)
}

/// The existing record with a partial update applied (omitted fields kept), checked against the
/// caller's project and the notification policy rules.
pub fn updated_task_record(
    existing: TaskRecord,
    req: UpdateTaskRequest,
    now_ms: i64,
) -> Result<TaskRecord, ScheduleError> {
    if let Some(caller_pid) = req.caller_project_id.as_deref()
        && existing.project_id != caller_pid
    {
        return Err(ScheduleError::PermissionDenied(format!(
            "scheduled task '{}' belongs to a different project",
            req.id
        )));
    }

    let next_title = match req.title {
        Some(t) => {
            let trimmed = t.trim();
            if trimmed.is_empty() {
                return Err(ScheduleError::InvalidRequest(
                    "title must be non-empty".to_owned(),
                ));
            }
            trimmed.to_owned()
        }
        None => existing.title.clone(),
    };

    let next_prompt = match req.prompt {
        Some(p) => {
            let trimmed = p.trim();
            if trimmed.is_empty() {
                return Err(ScheduleError::InvalidRequest(
                    "prompt must be non-empty".to_owned(),
                ));
            }
            trimmed.to_owned()
        }
        None => existing.prompt.clone(),
    };

    let next_enabled = req.enabled.unwrap_or(existing.enabled);
    let next_fresh_session = req.fresh_session.unwrap_or(existing.fresh_session);
    let next_policy = req
        .notification_policy
        .unwrap_or(existing.notification_policy);

    let explicit_unbind = matches!(req.bound_thread_id, Some(None));
    let next_bound_thread_id = match req.bound_thread_id {
        None => existing.bound_thread_id.clone(),
        Some(None) => None,
        Some(Some(tid)) => {
            let trimmed = tid.trim();
            if trimmed.is_empty() {
                return Err(ScheduleError::InvalidRequest(
                    "boundThreadId must be non-empty when provided".to_owned(),
                ));
            }
            Some(trimmed.to_owned())
        }
    };

    if explicit_unbind && next_policy == StoredNotificationPolicy::ImportantUpdates {
        return Err(ScheduleError::InvalidRequest(
            "cannot unbind a scheduled task with notificationPolicy 'important_updates' unless notificationPolicy is changed to 'all_runs' or 'failed_runs_only'".to_owned(),
        ));
    }
    if req.notification_policy == Some(StoredNotificationPolicy::ImportantUpdates)
        && next_bound_thread_id.is_none()
        && !next_fresh_session
    {
        return Err(ScheduleError::InvalidRequest(
            "notificationPolicy 'important_updates' requires a boundThreadId or freshSession"
                .to_owned(),
        ));
    }

    let was_webhook = existing.schedule.is_webhook();
    let schedule_replaced = req.schedule.is_some();
    let mut next_schedule = match req.schedule {
        Some(sched) => sched.validate_and_normalize()?,
        None => existing.schedule.clone(),
    };

    if schedule_replaced
        && let (
            StoredSchedule::Webhook {
                filters: old_filters,
                dedupe: old_dedupe,
                ..
            },
            StoredSchedule::Webhook {
                filters: new_filters,
                dedupe: new_dedupe,
                ..
            },
        ) = (&existing.schedule, &mut next_schedule)
    {
        if req.preserve_webhook_filters && new_filters.is_none() {
            *new_filters = old_filters.clone();
        }
        if req.preserve_webhook_dedupe && new_dedupe.is_none() {
            *new_dedupe = old_dedupe.clone();
        }
    }

    if let Some(filters_override) = req.webhook_filters {
        match &mut next_schedule {
            StoredSchedule::Webhook { filters, .. } => {
                *filters = match filters_override {
                    None => None,
                    Some(list) if list.is_empty() => None,
                    Some(list) => Some(list),
                };
            }
            _ => {
                return Err(ScheduleError::InvalidRequest(
                    "webhook filters can only be updated on a webhook scheduled task".to_owned(),
                ));
            }
        }
    }

    let is_webhook = next_schedule.is_webhook();
    let (next_webhook_token, next_webhook_secret_digest, mut next_webhook_secret_ref) =
        if !is_webhook {
            (None, None, None)
        } else {
            // Moving from non-webhook -> webhook rotates/generates a fresh opaque token.
            let token = if was_webhook {
                existing
                    .webhook_token
                    .clone()
                    .unwrap_or_else(goat2_host_kit::util::new_token)
            } else {
                goat2_host_kit::util::new_token()
            };

            let digest = match &req.webhook_secret {
                None => {
                    if was_webhook {
                        existing.webhook_secret_digest.clone()
                    } else {
                        None
                    }
                }
                Some(None) => None,
                Some(Some(raw)) if raw.is_empty() => None,
                Some(Some(raw)) => Some(digest_webhook_secret(raw)),
            };

            let secret_ref = match &req.webhook_signature_secret_ref {
                None => {
                    if was_webhook {
                        existing.webhook_signature_secret_ref.clone()
                    } else {
                        None
                    }
                }
                Some(None) => None,
                Some(Some(raw)) => {
                    let trimmed = raw.trim();
                    if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed.to_owned())
                    }
                }
            };

            (Some(token), digest, secret_ref)
        };

    if let Some(sig) = next_schedule.webhook_signature_mut() {
        if req.webhook_signature_secret_ref.is_some() {
            sig.secret_ref = next_webhook_secret_ref.clone();
        } else if let Some(sig_ref) = sig
            .secret_ref
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            next_webhook_secret_ref = Some(sig_ref.to_owned());
            sig.secret_ref = next_webhook_secret_ref.clone();
        } else {
            sig.secret_ref = next_webhook_secret_ref.clone();
        }

        if next_webhook_secret_digest.is_some() || next_webhook_secret_ref.is_some() {
            sig.secret_set = true;
        } else if matches!(req.webhook_secret, Some(None))
            || matches!(req.webhook_signature_secret_ref, Some(None))
        {
            sig.secret_set = false;
        }
    }

    let schedule_changed = schedule_replaced && next_schedule != existing.schedule;
    let next_run_at_ms = if !next_enabled || is_webhook {
        None
    } else if !existing.enabled || schedule_changed || existing.next_run_at_ms.is_none() {
        compute_next_run_for(&existing.id, &next_schedule, &existing.timing, now_ms)
    } else {
        existing.next_run_at_ms
    };

    let next_gate_script = match req.gate_script {
        None => existing.gate_script.clone(),
        Some(None) => None,
        Some(Some(raw)) => normalize_gate_script(Some(raw))?,
    };
    let next_gate_timeout_ms = match req.gate_timeout_ms {
        None => existing.gate_timeout_ms,
        Some(None) => None,
        Some(Some(ms)) => normalize_gate_timeout_ms(Some(ms))?,
    };
    let next_creator_runtime_mode = req
        .creator_runtime_mode
        .or_else(|| existing.creator_runtime_mode.clone());
    let updated = TaskRecord {
        title: next_title,
        prompt: next_prompt,
        enabled: next_enabled,
        bound_thread_id: next_bound_thread_id,
        fresh_session: next_fresh_session,
        schedule: next_schedule,
        notification_policy: next_policy,
        next_run_at_ms,
        webhook_token: next_webhook_token,
        webhook_secret_digest: next_webhook_secret_digest,
        webhook_signature_secret_ref: next_webhook_secret_ref,
        creator_runtime_mode: next_creator_runtime_mode,
        gate_script: next_gate_script,
        gate_timeout_ms: next_gate_timeout_ms,
        updated_at_ms: now_ms,
        ..existing
    };

    Ok(updated)
}
