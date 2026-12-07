//! Thread, project and card JSON summaries, schedule conversion and runtime mode ranks.

use super::*;

pub(super) const SUMMARY_MODEL_MAX_CHARS: usize = 80;
pub(super) const SUMMARY_BRANCH_MAX_CHARS: usize = 120;
/// Room a `child.started` or `input.accepted` line needs besides its task text (ids, keys,
/// field names), so a task that passes `thread.start`'s check also fits both lines.
pub(super) const TASK_LOG_LINE_ROOM: usize = 1024;

/// Return the first non-empty trimmed line of `text`, capped cleanly to `max_chars` characters.
pub(super) fn compact_single_line(text: &str, max_chars: usize) -> Option<String> {
    let first = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    if first.chars().count() <= max_chars {
        return Some(first.to_owned());
    }
    let keep = max_chars.saturating_sub(1);
    let prefix: String = first.chars().take(keep).collect();
    Some(format!("{}…", prefix.trim_end()))
}

/// v1 `OrchestratorMcpThreadFoldState` (`"attention"` | `"working"` | `"finished"`).
pub(super) fn thread_fold_state(card: &ThreadCard, busy: bool) -> &'static str {
    if card.fenced.is_some()
        || card.needs_you.is_some()
        || card.status == ThreadStatus::NeedsYou
        || card.status == ThreadStatus::Failed
        || card.children.needs_you > 0
        || card.children.failed > 0
    {
        "attention"
    } else if busy
        || card.status == ThreadStatus::Running
        || card.active_run_id.is_some()
        || card.children.running > 0
    {
        "working"
    } else {
        "finished"
    }
}

/// Compact high-signal summary for `thread.list` / `thread.search` (`detail: "summary"`).
pub(super) fn thread_summary_json(card: &ThreadCard, busy: bool) -> serde_json::Value {
    let mut value = json!({
        "threadId": card.id,
        "title": compact_single_line(&card.title, SUMMARY_LINE_MAX_CHARS).unwrap_or_default(),
        "status": card.status,
        "foldState": thread_fold_state(card, busy),
        "updatedAt": card.updated_at,
    });
    if let Some(pid) = &card.project_id {
        value["projectId"] = json!(pid);
    }
    if !card.engine.model_selection.model.is_empty() {
        let model = clamp_chars(&card.engine.model_selection.model, SUMMARY_MODEL_MAX_CHARS);
        value["model"] = json!(model);
    }
    if let Some(branch) = card
        .workspace
        .as_ref()
        .and_then(|w| w.branch.as_deref())
        .filter(|b| !b.is_empty())
    {
        value["branch"] = json!(clamp_chars(branch, SUMMARY_BRANCH_MAX_CHARS));
    }
    if let Some(line) = compact_single_line(&card.latest_answer_excerpt, SUMMARY_LINE_MAX_CHARS) {
        value["lastAnsweredLine"] = json!(line);
    }
    if let Some(fenced) = &card.fenced {
        value["fenced"] = json!(fenced);
    }
    if let Some(wait) = &card.provider_wait {
        value["providerWait"] = json!(wait);
    }
    value
}

/// Full thread record for `thread.list` / `thread.search` (`detail: "full"`).
pub(super) fn thread_full_json(card: &ThreadCard, busy: bool) -> serde_json::Value {
    let mut value = card_json(card);
    value["kind"] = json!(card.kind);
    value["foldState"] = json!(thread_fold_state(card, busy));
    if let Some(pid) = &card.project_id {
        value["projectId"] = json!(pid);
    }
    if !card.engine.model_selection.model.is_empty() {
        value["model"] = json!(card.engine.model_selection.model);
    }
    if !card.engine.provider_instance_id.as_str().is_empty() {
        value["providerInstanceId"] = json!(card.engine.provider_instance_id);
    }
    if let Some(branch) = card
        .workspace
        .as_ref()
        .and_then(|w| w.branch.as_deref())
        .filter(|b| !b.is_empty())
    {
        value["branch"] = json!(branch);
    }
    if let Some(line) = compact_single_line(&card.latest_answer_excerpt, SUMMARY_LINE_MAX_CHARS) {
        value["lastAnsweredLine"] = json!(line);
    }
    if let Some(active) = &card.active_run_id {
        value["activeRunId"] = json!(active);
    }
    if let Some(outcome) = &card.latest_run_outcome {
        value["latestRunOutcome"] = json!(outcome);
    }
    if let Some(settled) = &card.settled_at {
        value["settledAt"] = json!(settled);
    }
    if let Some(snoozed) = &card.snoozed_until {
        value["snoozedUntil"] = json!(snoozed);
    }
    if let Some(archived) = &card.archived_at {
        value["archivedAt"] = json!(archived);
    }
    value
}

/// Compact summary for `project.list` (`detail: "summary"`).
pub(super) fn project_summary_json(project: &goat2_contracts::Project) -> serde_json::Value {
    let mut value = json!({
        "id": project.id,
        "title": project.title,
        "workspaceRoot": project.workspace_root,
        "scriptCount": project.scripts.len(),
        "updatedAt": project.updated_at,
    });
    if let Some(model) = &project.default_model_selection {
        let label = if model.instance_id.as_str().is_empty() {
            model.model.clone()
        } else {
            format!("{}/{}", model.instance_id, model.model)
        };
        value["defaultModel"] = json!(clamp_chars(&label, SUMMARY_MODEL_MAX_CHARS));
    }
    if let Some(pinned) = &project.pinned_at {
        value["pinnedAt"] = json!(pinned);
    }
    if let Some(archived) = &project.archived_at {
        value["archivedAt"] = json!(archived);
    }
    value
}

/// A child as its parent reads it. `fenced` (C5-3, only when set): the host stopped writing the
/// thread after a failed log write; its run and requests are gone until the host restarts, whatever
/// the last written status says. Pass the card through [Host::with_fence].
pub(super) fn card_json(card: &ThreadCard) -> serde_json::Value {
    let mut value = json!({
        "threadId": card.id,
        "title": card.title,
        "status": card.status,
        "lastExcerpt": card.latest_answer_excerpt,
        "needsYou": card.needs_you,
        "updatedAt": card.updated_at,
        "link": format!("[{}](goat-thread://v1/{})", card.title, card.id),
    });
    if let Some(fenced) = &card.fenced {
        value["fenced"] = json!(fenced);
    }
    if let Some(wait) = &card.provider_wait {
        value["providerWait"] = json!(wait);
    }
    value
}

pub(super) fn inventory_error(error: crate::worktree::inventory::InventoryError) -> SurfaceResult {
    use crate::worktree::inventory::InventoryError;
    match error {
        InventoryError::InvalidRequest(message) => {
            err(ErrorCode::InvalidRequest, "invalid_request", message)
        }
        InventoryError::Unavailable(message) => {
            err(ErrorCode::Unavailable, "projects_unavailable", message)
        }
    }
}

pub(super) fn schedule_error_to_surface(
    error: crate::scheduled_tasks::ScheduleError,
) -> SurfaceResult {
    use crate::scheduled_tasks::ScheduleError;
    match error {
        ScheduleError::NotFound(msg) => err(ErrorCode::NotFound, "scheduled_task_not_found", msg),
        ScheduleError::InvalidRequest(msg) => err(ErrorCode::InvalidRequest, "invalid_params", msg),
        ScheduleError::PermissionDenied(msg) => {
            err(ErrorCode::PermissionDenied, "not_allowed", msg)
        }
        ScheduleError::Conflict(msg) => err(ErrorCode::Conflict, "conflict", msg),
        ScheduleError::Internal(msg) => err(ErrorCode::Internal, "internal", msg),
    }
}

pub(super) fn convert_notification_policy(
    policy: crate::mcp::schedule::NotificationPolicy,
) -> crate::scheduled_tasks::StoredNotificationPolicy {
    use crate::mcp::schedule::NotificationPolicy;
    use crate::scheduled_tasks::StoredNotificationPolicy;
    match policy {
        NotificationPolicy::AllRuns => StoredNotificationPolicy::AllRuns,
        NotificationPolicy::FailedRunsOnly => StoredNotificationPolicy::FailedRunsOnly,
        NotificationPolicy::ImportantUpdates => StoredNotificationPolicy::ImportantUpdates,
    }
}

pub(super) fn convert_schedule_trigger(
    trigger: &crate::mcp::schedule::ScheduleTriggerInput,
) -> (
    crate::scheduled_tasks::StoredSchedule,
    Option<String>,
    Option<String>,
) {
    use crate::mcp::schedule::{ScheduleTriggerKind, WebhookFilterOp};
    use crate::scheduled_tasks::{
        StoredSchedule, StoredWebhookDedupe, StoredWebhookFilter, StoredWebhookFilterOp,
        StoredWebhookSignature,
    };
    match trigger.kind {
        ScheduleTriggerKind::Interval => (
            StoredSchedule::Interval {
                every_ms: trigger.every_ms.unwrap_or(60_000),
            },
            None,
            None,
        ),
        ScheduleTriggerKind::FixedTime => (
            StoredSchedule::FixedTime {
                time_of_day: trigger.time_of_day.clone().unwrap_or_default(),
                weekdays: trigger.weekdays.clone().flatten(),
            },
            None,
            None,
        ),
        ScheduleTriggerKind::Webhook => {
            let sig_input = trigger.signature.as_ref().and_then(|o| o.as_ref());
            let secret = sig_input.and_then(|s| s.secret.clone());
            let secret_ref = sig_input.and_then(|s| s.secret_ref.clone());
            let signature = sig_input.map(|s| StoredWebhookSignature {
                header: s.header.clone(),
                prefix: s.prefix.clone(),
                encoding: s.encoding.clone(),
                required: s.required,
                secret_set: s.secret_set.unwrap_or(false)
                    || s.secret.as_deref().is_some_and(|v| !v.is_empty())
                    || s.secret_ref
                        .as_deref()
                        .is_some_and(|v| !v.trim().is_empty()),
                secret_ref: s.secret_ref.clone(),
            });
            let dedupe =
                trigger
                    .dedupe
                    .as_ref()
                    .and_then(|o| o.as_ref())
                    .map(|d| StoredWebhookDedupe {
                        replay_key: d.replay_key.clone(),
                        coalesce_key: d.coalesce_key.clone(),
                        coalesce_window_seconds: d.coalesce_window_seconds,
                    });
            let filters = trigger
                .filters
                .as_ref()
                .and_then(|o| o.as_ref())
                .map(|list| {
                    list.iter()
                        .map(|f| StoredWebhookFilter {
                            path: f.path.clone(),
                            op: match f.op {
                                WebhookFilterOp::Equals => StoredWebhookFilterOp::Equals,
                                WebhookFilterOp::NotEquals => StoredWebhookFilterOp::NotEquals,
                                WebhookFilterOp::StartsWith => StoredWebhookFilterOp::StartsWith,
                                WebhookFilterOp::In => StoredWebhookFilterOp::In,
                                WebhookFilterOp::Exists => StoredWebhookFilterOp::Exists,
                            },
                            value: f.value.clone(),
                        })
                        .collect()
                });
            (
                StoredSchedule::Webhook {
                    signature,
                    max_delivery_age_minutes: trigger.max_delivery_age_minutes.flatten(),
                    dedupe,
                    filters,
                    allow_checks_without_pull_request: trigger
                        .allow_checks_without_pull_request
                        .flatten(),
                },
                secret,
                secret_ref,
            )
        }
    }
}

pub(super) fn derive_schedule_title(prompt: &str) -> String {
    let first = prompt
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("Scheduled task");
    clamp_chars(first, 80)
}

pub(super) fn runtime_mode_rank(mode: &goat2_contracts::RuntimeMode) -> u8 {
    use goat2_contracts::RuntimeMode;
    match mode {
        RuntimeMode::ApprovalRequired | RuntimeMode::Unknown(_) => 0,
        RuntimeMode::AutoAcceptEdits => 1,
        RuntimeMode::Auto => 2,
        RuntimeMode::FullAccess => 3,
    }
}

pub(super) fn normalize_runtime_mode(
    mode: &goat2_contracts::RuntimeMode,
) -> goat2_contracts::RuntimeMode {
    use goat2_contracts::RuntimeMode;
    match mode {
        RuntimeMode::Unknown(_) => RuntimeMode::ApprovalRequired,
        other => other.clone(),
    }
}
