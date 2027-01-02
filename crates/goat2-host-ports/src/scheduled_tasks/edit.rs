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
    if schedule.is_app_event() {
        refuse_app_event_team_routine(prompt)?;
    }
    let is_webhook = schedule.is_webhook();
    if is_webhook {
        check_webhook_secret(&schedule, None, req.webhook_secret.as_deref())?;
        refuse_webhook_team_routine(prompt)?;
    }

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
        compute_next_run_for(&id, &schedule, &timing, req.starts_at_ms, now_ms)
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
        creator_project_id: req.creator_project_id,
        gate_script,
        gate_timeout_ms,
        timing,
        starts_at_ms: req.starts_at_ms,
        expires_at_ms: req.expires_at_ms,
        created_at_ms: now_ms,
        updated_at_ms: now_ms,
    };
    super::starts::check_window(record.starts_at_ms, record.expires_at_ms)
        .map_err(ScheduleError::InvalidRequest)?;
    super::expiry::check_expiry(&record, now_ms)?;

    Ok(record)
}

/// The existing record with a partial update applied (omitted fields kept), checked against the
/// caller's project and the notification policy rules.
pub fn updated_task_record(
    existing: TaskRecord,
    req: UpdateTaskRequest,
    now_ms: i64,
) -> Result<TaskRecord, ScheduleError> {
    existing.check_caller(req.caller_project_id.as_deref())?;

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

    // A task bound to a thread of its project is that project's own from then on ([super::scope]).
    // The thread a freshSession task makes for itself does not come through here.
    let next_creator_project_id = match &req.bound_thread_id {
        Some(Some(_)) => Some(existing.project_id.clone()),
        _ => existing.creator_project_id.clone(),
    };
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

    // `scheme` and `captureMode` never come back to clients (older decoders deny unknown fields),
    // so a schedule a client sends back without them keeps the stored ones.
    if schedule_replaced
        && let (
            StoredSchedule::Webhook {
                signature: old_signature,
                capture_mode: old_capture,
                ..
            },
            StoredSchedule::Webhook {
                signature: new_signature,
                capture_mode: new_capture,
                ..
            },
        ) = (&existing.schedule, &mut next_schedule)
    {
        if new_capture.is_none() {
            *new_capture = *old_capture;
        }
        if let (Some(old), Some(new)) = (old_signature, new_signature.as_mut())
            && new.scheme.is_none()
        {
            new.scheme = old.scheme.clone();
        }
    }
    if next_schedule.is_app_event() {
        refuse_app_event_team_routine(&next_prompt)?;
    }
    if next_schedule.is_webhook() {
        refuse_webhook_team_routine(&next_prompt)?;
        let new_secret = match &req.webhook_secret {
            Some(Some(raw)) => Some(raw.as_str()),
            _ => None,
        };
        check_webhook_secret(&next_schedule, Some(&existing.schedule), new_secret)?;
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
    let sets_window = req.starts_at_ms.is_some() || req.expires_at_ms.is_some();
    let next_starts_at_ms = req.starts_at_ms.unwrap_or(existing.starts_at_ms);
    // A start that is past, before and after the change, moves no run.
    let start_moved = next_starts_at_ms != existing.starts_at_ms
        && next_starts_at_ms.max(existing.starts_at_ms) > Some(now_ms);
    let turned_on = req.enabled == Some(true);
    let next_run_at_ms = if !next_enabled || is_webhook {
        None
    } else if !existing.enabled
        || schedule_changed
        || start_moved
        || existing.next_run_at_ms.is_none()
    {
        compute_next_run_for(
            &existing.id,
            &next_schedule,
            &existing.timing,
            next_starts_at_ms,
            now_ms,
        )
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
        creator_project_id: next_creator_project_id,
        gate_script: next_gate_script,
        gate_timeout_ms: next_gate_timeout_ms,
        starts_at_ms: next_starts_at_ms,
        expires_at_ms: req.expires_at_ms.unwrap_or(existing.expires_at_ms),
        updated_at_ms: now_ms,
        ..existing
    };
    if sets_window {
        super::starts::check_window(updated.starts_at_ms, updated.expires_at_ms)
            .map_err(ScheduleError::InvalidRequest)?;
    }
    if sets_window || turned_on {
        super::expiry::check_expiry(&updated, now_ms)?;
    }

    Ok(updated)
}

/// A team routine definition is not a webhook prompt: the webhook template would rewrite its
/// step tokens before the team runner parses it, so the combination is refused on save.
pub(crate) fn refuse_webhook_team_routine(prompt: &str) -> Result<(), ScheduleError> {
    if is_team_routine_prompt(prompt) {
        return Err(ScheduleError::InvalidRequest(
            "team routines cannot use a webhook trigger yet; use an interval or fixed_time schedule".to_owned(),
        ));
    }
    Ok(())
}

/// A team routine definition is not an app event prompt either: the event frame appended to the
/// prompt would corrupt the inline team spec, so the combination is refused on save.
pub(crate) fn refuse_app_event_team_routine(prompt: &str) -> Result<(), ScheduleError> {
    if is_team_routine_prompt(prompt) {
        return Err(ScheduleError::InvalidRequest(
            "team routines cannot use an app event trigger yet; use an interval or fixed_time schedule".to_owned(),
        ));
    }
    Ok(())
}

/// A signed webhook routine needs its signing secret: on create, and again whenever the way it
/// authenticates changes (a new scheme verifies a differently encoded key). A Standard Webhooks
/// secret must decode (`whsec_` + base64). Runs before anything is stored.
pub(crate) fn check_webhook_secret(
    next: &StoredSchedule,
    existing: Option<&StoredSchedule>,
    new_secret: Option<&str>,
) -> Result<(), ScheduleError> {
    let Some(signature) = next.webhook_signature() else {
        return Ok(());
    };
    let new_secret = new_secret.filter(|s| !s.trim().is_empty());
    let unchanged = existing.is_some_and(|old| old.webhook_auth() == next.webhook_auth());
    if new_secret.is_none() && !unchanged {
        return Err(ScheduleError::InvalidRequest(
            "a signed webhook routine needs its signing secret (signature.secret or signature.secretRef) when the signature is set or its scheme changes".to_owned(),
        ));
    }
    if signature.effective_scheme() == "standard_webhooks"
        && let Some(raw) = new_secret
        && goat2_host_gateway::gateway::webhooks::decode_standard_webhooks_secret(raw).is_err()
    {
        return Err(ScheduleError::InvalidRequest(
            "a standard_webhooks secret must be base64, optionally prefixed whsec_".to_owned(),
        ));
    }
    Ok(())
}

/// Maps a [ScheduleError] to the WebSocket [crate::api::CommandError] envelope.
pub use super::pending_rotations::rotate_ws_command;

/// A WebSocket `list_scheduled_tasks` project filter: validated when present, trimmed, blank as none.
#[allow(clippy::result_large_err)] // reason: CommandError is the standard host command error type
pub fn ws_project_filter(
    project_id: Option<&str>,
) -> Result<Option<&str>, crate::api::CommandError> {
    use crate::mcp::schedule::{MAX_ID_UTF16, validate_nonblank_bounded};
    if let Some(pid) = project_id {
        validate_nonblank_bounded("projectId", pid, MAX_ID_UTF16)
            .map_err(|msg| crate::api::command_error(crate::api::Reason::InvalidRequest, msg))?;
    }
    Ok(project_id.map(str::trim).filter(|s| !s.is_empty()))
}

/// A WebSocket command's `scheduledTaskId`: nonblank and within the id bound.
#[allow(clippy::result_large_err)] // reason: CommandError is the standard host command error type
pub fn validate_ws_task_id(id: &str) -> Result<(), crate::api::CommandError> {
    use crate::mcp::schedule::{MAX_ID_UTF16, validate_nonblank_bounded};
    validate_nonblank_bounded("scheduledTaskId", id, MAX_ID_UTF16)
        .map_err(|msg| crate::api::command_error(crate::api::Reason::InvalidRequest, msg))
}

pub fn schedule_command_error(error: ScheduleError) -> crate::api::CommandError {
    use crate::api::{Reason, command_error};
    match error {
        ScheduleError::NotFound(msg) => command_error(Reason::ScheduledTaskNotFound, msg),
        ScheduleError::InvalidRequest(msg) => command_error(Reason::InvalidRequest, msg),
        ScheduleError::PermissionDenied(msg) => command_error(Reason::NotAllowed, msg),
        ScheduleError::Conflict(msg) | ScheduleError::Held(msg) => {
            command_error(Reason::ScheduledTaskBusy, msg)
        }
        ScheduleError::Internal(msg) => command_error(Reason::Internal, msg),
    }
}

/// Validates wire [goat2_contracts::ScheduledTaskSchedule] fields before storage conversion.
pub fn validate_ws_schedule(
    schedule: &goat2_contracts::ScheduledTaskSchedule,
) -> Result<(), String> {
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
        ScheduledTaskSchedule::Webhook { signature, .. } => {
            super::ws_webhooks::validate_signature(signature.as_ref())
        }
        // mcp_event and thread_event are checked in full by StoredSchedule::validate_and_normalize.
        ScheduledTaskSchedule::McpEvent { .. } | ScheduledTaskSchedule::ThreadEvent { .. } => {
            Ok(())
        }
        s @ ScheduledTaskSchedule::AppEvent { .. } => super::ws_app_events::validate_schedule(s),
    }
}

/// Returns `true` if `prompt` selects a declarative team routine (inline JSON/TOML or `team-routine:<id>`).
pub fn is_team_routine_prompt(prompt: &str) -> bool {
    let trimmed = prompt.trim();
    trimmed.starts_with("goat-team-routine/v1\n") || trimmed.starts_with("team-routine:")
}

/// What a phone or temporary web socket sees instead of an inline team-routine body.
pub const TEAM_ROUTINE_REDACTED_PROMPT: &str = "[team routine definition available on desktop]";

/// Whether a prompt a phone sends must stay local-UI only: a team routine (which acquires
/// full-access authority and runs nested gate commands) or the redaction placeholder itself
/// (which would overwrite the stored definition).
pub fn is_local_ui_only_prompt(prompt: &str) -> bool {
    is_team_routine_prompt(prompt) || prompt.trim() == TEAM_ROUTINE_REDACTED_PROMPT
}

/// Takes every webhook address out of a [goat2_contracts::CommandValue] that answers another computer: the path and
/// the public address carry the routine's URL token, and a credential never crosses Pen 2.
pub fn strip_webhook_addresses(value: &mut goat2_contracts::CommandValue) {
    let tasks = (value.scheduled_tasks.iter_mut().flatten())
        .chain(value.scheduled_task.as_deref_mut())
        .chain(
            value
                .scheduled_task_run
                .as_deref_mut()
                .map(|run| &mut run.task),
        );
    for task in tasks {
        task.webhook_path = None;
        task.webhook_url = None;
        task.webhook_url_unavailable_reason = None;
    }
}

/// Strips desktop-only `gate_script`, `gate_timeout_ms`, and inline team-routine bodies (which
/// may contain routine- or step-level gate commands) from any scheduled task views in a
/// [goat2_contracts::CommandValue] before sending to a phone or temporary-web socket.
pub fn strip_nonlocal_scheduled_task_fields(value: &mut goat2_contracts::CommandValue) {
    fn strip_task(task: &mut goat2_contracts::ScheduledTaskView) {
        task.gate_script = None;
        task.gate_timeout_ms = None;
        // The ingress path and the public address carry the routine's URL token: the local owner UI only.
        task.webhook_path = None;
        task.webhook_url = None;
        if task.prompt.trim_start().starts_with("goat-team-routine/v1") {
            task.prompt = TEAM_ROUTINE_REDACTED_PROMPT.to_owned();
        }
    }
    if let Some(tasks) = value.scheduled_tasks.as_mut() {
        for task in tasks {
            strip_task(task);
        }
    }
    if let Some(task) = value.scheduled_task.as_deref_mut() {
        strip_task(task);
    }
    if let Some(run) = value.scheduled_task_run.as_deref_mut() {
        strip_task(&mut run.task);
    }
    if let Some(rotation) = value.scheduled_task_webhook_rotation.as_deref_mut() {
        strip_task(&mut rotation.task);
    }
}

/// Resolves creator runtime mode on local WS `create_scheduled_task`, enforcing FullAccess for
/// `gateScript` and persisting FullAccess creator authority for unbound local-UI team routines
/// (never elevating above a bound thread's runtime mode).
pub fn resolve_ws_create_authority(
    bound_mode: Option<goat2_contracts::RuntimeMode>,
    has_gate_script: bool,
    is_team_routine: bool,
) -> Result<Option<goat2_contracts::RuntimeMode>, ScheduleError> {
    if has_gate_script {
        return match bound_mode {
            Some(goat2_contracts::RuntimeMode::FullAccess) | None => {
                Ok(Some(goat2_contracts::RuntimeMode::FullAccess))
            }
            Some(_) => Err(ScheduleError::PermissionDenied(
                "gateScript requires full-access runtime mode".to_owned(),
            )),
        };
    }
    if is_team_routine && bound_mode.is_none() {
        return Ok(Some(goat2_contracts::RuntimeMode::FullAccess));
    }
    Ok(bound_mode)
}

/// Validates merged task authority and project binding under the scheduled-task store lock on WS
/// `update_scheduled_task`, covering explicit gate edits as well as rebinding or unbinding while
/// retaining an existing `gateScript`.
pub fn prepare_ws_update_authority(
    existing: &TaskRecord,
    req: &mut UpdateTaskRequest,
    lookup_thread: impl Fn(&str) -> Option<(String, goat2_contracts::RuntimeMode)>,
) -> Result<(), ScheduleError> {
    let effective_bound = match &req.bound_thread_id {
        None => existing.bound_thread_id.clone(),
        Some(None) => None,
        Some(Some(tid)) => {
            let trimmed = tid.trim();
            if trimmed.is_empty() {
                return Err(ScheduleError::InvalidRequest(
                    "boundThreadId must be non-empty when provided".to_owned(),
                ));
            }
            let Some((bound_project, _)) = lookup_thread(trimmed) else {
                return Err(ScheduleError::NotFound(format!(
                    "bound thread '{trimmed}' not found"
                )));
            };
            if existing.project_id != bound_project {
                return Err(ScheduleError::InvalidRequest(
                    "boundThreadId belongs to a different project than the scheduled task"
                        .to_owned(),
                ));
            }
            Some(trimmed.to_owned())
        }
    };

    let effective_gate_script = match &req.gate_script {
        None => existing.gate_script.is_some(),
        Some(None) => false,
        Some(Some(_)) => true,
    };

    if effective_gate_script {
        if let Some(tid) = effective_bound.as_deref() {
            let bound_mode = lookup_thread(tid).map(|(_, mode)| mode);
            if !matches!(bound_mode, Some(goat2_contracts::RuntimeMode::FullAccess)) {
                return Err(ScheduleError::PermissionDenied(
                    "gateScript requires full-access runtime mode".to_owned(),
                ));
            }
        } else {
            match existing.creator_runtime_mode {
                Some(goat2_contracts::RuntimeMode::FullAccess) => {}
                Some(_) => {
                    return Err(ScheduleError::PermissionDenied(
                        "gateScript requires full-access runtime mode".to_owned(),
                    ));
                }
                None => {
                    if let Some(prev_tid) = existing.bound_thread_id.as_deref() {
                        let prev_mode = lookup_thread(prev_tid).map(|(_, mode)| mode);
                        if !matches!(prev_mode, Some(goat2_contracts::RuntimeMode::FullAccess)) {
                            return Err(ScheduleError::PermissionDenied(
                                "gateScript requires full-access runtime mode".to_owned(),
                            ));
                        }
                        req.creator_runtime_mode = Some(goat2_contracts::RuntimeMode::FullAccess);
                    } else if matches!(req.gate_script, Some(Some(_))) {
                        req.creator_runtime_mode = Some(goat2_contracts::RuntimeMode::FullAccess);
                    } else {
                        return Err(ScheduleError::PermissionDenied(
                            "gateScript requires full-access runtime mode".to_owned(),
                        ));
                    }
                }
            }
        }
    }

    let effective_prompt = req.prompt.as_deref().unwrap_or(existing.prompt.as_str());
    if req.prompt.is_some()
        && is_team_routine_prompt(effective_prompt)
        && effective_bound.is_none()
        && existing.creator_runtime_mode.is_none()
        && req.creator_runtime_mode.is_none()
    {
        req.creator_runtime_mode = Some(goat2_contracts::RuntimeMode::FullAccess);
    }

    Ok(())
}

/// Validates pure WS `create_scheduled_task` inputs and converts the schedule to [StoredSchedule].
#[allow(clippy::result_large_err)] // reason: wire command error envelope
pub fn validate_ws_create_fields(
    prompt: &str,
    title: Option<&str>,
    project_id: Option<&str>,
    bound_thread_id: Option<&str>,
    schedule: goat2_contracts::ScheduledTaskSchedule,
) -> Result<(StoredSchedule, Option<String>, Option<String>), crate::api::CommandError> {
    use crate::api::{Reason, command_error};
    use crate::mcp::schedule::{
        MAX_ID_UTF16, validate_nonblank_bounded, validate_prompt, validate_title,
    };
    if let Err(msg) = validate_prompt(prompt) {
        return Err(command_error(Reason::InvalidRequest, msg));
    }
    if let Some(t) = title
        && let Err(msg) = validate_title(t)
    {
        return Err(command_error(Reason::InvalidRequest, msg));
    }
    if let Some(pid) = project_id
        && let Err(msg) = validate_nonblank_bounded("projectId", pid, MAX_ID_UTF16)
    {
        return Err(command_error(Reason::InvalidRequest, msg));
    }
    if let Some(tid) = bound_thread_id
        && let Err(msg) = validate_nonblank_bounded("boundThreadId", tid, MAX_ID_UTF16)
    {
        return Err(command_error(Reason::InvalidRequest, msg));
    }
    if let Err(msg) = validate_ws_schedule(&schedule) {
        return Err(command_error(Reason::InvalidRequest, msg));
    }
    let stored_schedule: StoredSchedule = schedule.into();
    let explicit_project_id = project_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let resolved_bound = bound_thread_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Ok((stored_schedule, explicit_project_id, resolved_bound))
}

/// Validates pure WS `update_scheduled_task` inputs and converts an optional schedule.
#[allow(clippy::result_large_err)] // reason: wire command error envelope
pub fn validate_ws_update_fields(
    scheduled_task_id: &str,
    prompt: Option<&str>,
    title: Option<&str>,
    schedule: Option<goat2_contracts::ScheduledTaskSchedule>,
) -> Result<Option<StoredSchedule>, crate::api::CommandError> {
    use crate::api::{Reason, command_error};
    use crate::mcp::schedule::{
        MAX_ID_UTF16, validate_nonblank_bounded, validate_prompt, validate_title,
    };
    if let Err(msg) = validate_nonblank_bounded("scheduledTaskId", scheduled_task_id, MAX_ID_UTF16)
    {
        return Err(command_error(Reason::InvalidRequest, msg));
    }
    if let Some(p) = prompt
        && let Err(msg) = validate_prompt(p)
    {
        return Err(command_error(Reason::InvalidRequest, msg));
    }
    if let Some(t) = title
        && let Err(msg) = validate_title(t)
    {
        return Err(command_error(Reason::InvalidRequest, msg));
    }
    if let Some(sched) = schedule.as_ref()
        && let Err(msg) = validate_ws_schedule(sched)
    {
        return Err(command_error(Reason::InvalidRequest, msg));
    }
    Ok(schedule.map(StoredSchedule::from))
}
