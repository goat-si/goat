//! The pure helpers of goat2-host `core/mcp_ops.rs` that the MCP router uses (PART_HOT Wave 2 W2-ports).

use crate::api::Caller;

/// Return the active external MCP client grant when both the `ACTIVE_OUTSIDE_CLIENT` task-local
/// is set and `caller.thread_id` matches `client:<token_id>` (defense in depth).
pub fn outside_client_for_caller(caller: &Caller) -> Option<crate::auth::ClientTokenGrant> {
    let client = crate::auth::active_outside_client()?;
    if caller.thread_id.as_str() == format!("client:{}", client.token_id) {
        Some(client)
    } else {
        None
    }
}

// `is_plan_mode_key` lives in goat2-host-engines (W2-engines: the providers module reads it too).
pub use goat2_host_engines::providers::is_plan_mode_key;

pub fn is_plan_mode_option_id(id: &str) -> bool {
    let key: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    matches!(
        key.as_str(),
        "interactionmode" | "mode" | "permissionmode" | "collaborationmode"
    )
}

pub const SUMMARY_MODEL_MAX_CHARS: usize = 80;
pub const SUMMARY_BRANCH_MAX_CHARS: usize = 120;

/// v1 `OrchestratorMcpThreadFoldState` (`"attention"` | `"working"` | `"finished"`).
pub fn thread_fold_state(card: &goat2_contracts::ThreadCard, busy: bool) -> &'static str {
    if card.fenced.is_some()
        || card.needs_you.is_some()
        || card.status == goat2_contracts::ThreadStatus::NeedsYou
        || card.status == goat2_contracts::ThreadStatus::Failed
        || card.children.needs_you > 0
        || card.children.failed > 0
    {
        "attention"
    } else if busy
        || card.status == goat2_contracts::ThreadStatus::Running
        || card.active_run_id.is_some()
        || card.children.running > 0
    {
        "working"
    } else {
        "finished"
    }
}

/// Compact high-signal summary for `thread.list` / `thread.search` (`detail: "summary"`).
pub fn thread_summary_json(
    card: &goat2_contracts::ThreadCard,
    busy: bool,
    compact_line: impl Fn(&str, usize) -> Option<String>,
    summary_line_max_chars: usize,
) -> serde_json::Value {
    let mut value = serde_json::json!({
        "threadId": card.id,
        "title": compact_line(&card.title, summary_line_max_chars).unwrap_or_default(),
        "status": card.status,
        "foldState": thread_fold_state(card, busy),
        "updatedAt": card.updated_at,
    });
    if let Some(pid) = &card.project_id {
        value["projectId"] = serde_json::json!(pid);
    }
    if !card.engine.model_selection.model.is_empty() {
        let model = goat2_contracts::text::clamp_chars(
            &card.engine.model_selection.model,
            SUMMARY_MODEL_MAX_CHARS,
        );
        value["model"] = serde_json::json!(model);
    }
    if let Some(branch) = card
        .workspace
        .as_ref()
        .and_then(|w| w.branch.as_deref())
        .filter(|b| !b.is_empty())
    {
        value["branch"] = serde_json::json!(goat2_contracts::text::clamp_chars(
            branch,
            SUMMARY_BRANCH_MAX_CHARS
        ));
    }
    if let Some(line) = compact_line(&card.latest_answer_excerpt, summary_line_max_chars) {
        value["lastAnsweredLine"] = serde_json::json!(line);
    }
    if let Some(fenced) = &card.fenced {
        value["fenced"] = serde_json::json!(fenced);
    }
    if let Some(wait) = &card.provider_wait {
        value["providerWait"] = serde_json::json!(wait);
    }
    value
}

/// Full thread record for `thread.list` / `thread.search` (`detail: "full"`).
pub fn thread_full_json(
    card: &goat2_contracts::ThreadCard,
    busy: bool,
    compact_line: impl Fn(&str, usize) -> Option<String>,
    summary_line_max_chars: usize,
) -> serde_json::Value {
    let mut value = card_json(card);
    value["kind"] = serde_json::json!(card.kind);
    value["foldState"] = serde_json::json!(thread_fold_state(card, busy));
    if let Some(pid) = &card.project_id {
        value["projectId"] = serde_json::json!(pid);
    }
    if !card.engine.model_selection.model.is_empty() {
        value["model"] = serde_json::json!(card.engine.model_selection.model);
    }
    if !card.engine.provider_instance_id.as_str().is_empty() {
        value["providerInstanceId"] = serde_json::json!(card.engine.provider_instance_id);
    }
    if let Some(branch) = card
        .workspace
        .as_ref()
        .and_then(|w| w.branch.as_deref())
        .filter(|b| !b.is_empty())
    {
        value["branch"] = serde_json::json!(branch);
    }
    if let Some(line) = compact_line(&card.latest_answer_excerpt, summary_line_max_chars) {
        value["lastAnsweredLine"] = serde_json::json!(line);
    }
    if let Some(active) = &card.active_run_id {
        value["activeRunId"] = serde_json::json!(active);
    }
    if let Some(outcome) = &card.latest_run_outcome {
        value["latestRunOutcome"] = serde_json::json!(outcome);
    }
    if let Some(settled) = &card.settled_at {
        value["settledAt"] = serde_json::json!(settled);
    }
    if let Some(snoozed) = &card.snoozed_until {
        value["snoozedUntil"] = serde_json::json!(snoozed);
    }
    if let Some(archived) = &card.archived_at {
        value["archivedAt"] = serde_json::json!(archived);
    }
    value
}

/// Compact summary for `project.list` (`detail: "summary"`).
pub fn project_summary_json(project: &goat2_contracts::Project) -> serde_json::Value {
    let mut value = serde_json::json!({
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
        value["defaultModel"] = serde_json::json!(goat2_contracts::text::clamp_chars(
            &label,
            SUMMARY_MODEL_MAX_CHARS
        ));
    }
    if let Some(pinned) = &project.pinned_at {
        value["pinnedAt"] = serde_json::json!(pinned);
    }
    if let Some(archived) = &project.archived_at {
        value["archivedAt"] = serde_json::json!(archived);
    }
    value
}

/// A child as its parent reads it.
pub fn card_json(card: &goat2_contracts::ThreadCard) -> serde_json::Value {
    let mut value = serde_json::json!({
        "threadId": card.id,
        "title": card.title,
        "status": card.status,
        "lastExcerpt": card.latest_answer_excerpt,
        "needsYou": card.needs_you,
        "updatedAt": card.updated_at,
        "link": format!("[{}](goat-thread://v1/{})", card.title, card.id),
    });
    if let Some(parent) = &card.organized_parent_thread_id {
        value["organizedParentThreadId"] = serde_json::json!(parent);
    }
    if let Some(fenced) = &card.fenced {
        value["fenced"] = serde_json::json!(fenced);
    }
    if let Some(wait) = &card.provider_wait {
        value["providerWait"] = serde_json::json!(wait);
    }
    value
}

pub fn schedule_error_to_surface(
    error: crate::scheduled_tasks::ScheduleError,
) -> crate::api::SurfaceResult {
    use crate::api::{ErrorCode, SurfaceResult};
    use crate::scheduled_tasks::ScheduleError;
    let err = |code, reason: &str, msg| SurfaceResult::err(code, reason, msg, false);
    match error {
        ScheduleError::NotFound(msg) => err(ErrorCode::NotFound, "scheduled_task_not_found", msg),
        ScheduleError::InvalidRequest(msg) => err(ErrorCode::InvalidRequest, "invalid_params", msg),
        ScheduleError::PermissionDenied(msg) => {
            err(ErrorCode::PermissionDenied, "not_allowed", msg)
        }
        ScheduleError::Conflict(msg) | ScheduleError::Held(msg) => {
            err(ErrorCode::Conflict, "conflict", msg)
        }
        ScheduleError::Internal(msg) => err(ErrorCode::Internal, "internal", msg),
    }
}

pub fn convert_notification_policy(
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

/// [convert_schedule_trigger] for `schedule.update` against the task's stored schedule: an omitted
/// `mcp_event` or `thread_event` filter keeps the stored one (`null` clears it, a value replaces it).
pub fn update_trigger(
    trigger: &crate::mcp::schedule::ScheduleTriggerInput,
    existing: &crate::scheduled_tasks::StoredSchedule,
) -> (
    crate::scheduled_tasks::StoredSchedule,
    Option<String>,
    Option<String>,
) {
    use crate::scheduled_tasks::StoredSchedule;
    let (mut schedule, secret, secret_ref) = convert_schedule_trigger(trigger);
    if trigger.filter.is_none() {
        match (existing, &mut schedule) {
            (
                StoredSchedule::McpEvent { filter: old, .. },
                StoredSchedule::McpEvent { filter: new, .. },
            ) => {
                *new = old.clone();
            }
            (
                StoredSchedule::ThreadEvent { filter: old, .. },
                StoredSchedule::ThreadEvent { filter: new, .. },
            ) => *new = old.clone(),
            _ => {}
        }
    }
    (schedule, secret, secret_ref)
}

/// One MCP webhook filter as stored.
pub fn convert_webhook_filter(
    filter: &crate::mcp::schedule::WebhookFilterInput,
) -> crate::scheduled_tasks::StoredWebhookFilter {
    use crate::mcp::schedule::WebhookFilterOp;
    use crate::scheduled_tasks::{StoredWebhookFilter, StoredWebhookFilterOp};
    StoredWebhookFilter {
        path: filter.path.clone(),
        op: match filter.op {
            WebhookFilterOp::Equals => StoredWebhookFilterOp::Equals,
            WebhookFilterOp::NotEquals => StoredWebhookFilterOp::NotEquals,
            WebhookFilterOp::StartsWith => StoredWebhookFilterOp::StartsWith,
            WebhookFilterOp::In => StoredWebhookFilterOp::In,
            WebhookFilterOp::Exists => StoredWebhookFilterOp::Exists,
        },
        value: filter.value.clone(),
    }
}

/// The field-level routing change (B-06) a trigger asks for, applied by the service to the routing
/// as stored inside its locked update: `None` when the trigger names no routing field or is not a
/// webhook trigger (whose routing the service drops). Each given field is set, `null` clears it,
/// an omitted field keeps the stored one. A create applies it to no routing.
pub fn webhook_routing_patch(
    trigger: &crate::mcp::schedule::ScheduleTriggerInput,
) -> Option<crate::scheduled_tasks::WebhookRoutingPatch> {
    use crate::mcp::schedule::ScheduleTriggerKind;
    if trigger.kind != ScheduleTriggerKind::Webhook || !trigger.has_routing_fields() {
        return None;
    }
    Some(crate::scheduled_tasks::WebhookRoutingPatch {
        semantic_filter: trigger
            .semantic_filter
            .as_ref()
            .map(|filter| filter.as_ref().map(|f| f.to_stored())),
        delivery_mode: trigger
            .delivery_mode
            .map(|mode| mode.map(|m| m.to_stored())),
    })
}

/// The trigger part of a `schedule.update`, as the service takes it.
#[derive(Debug, Default)]
pub struct ScheduleUpdateTrigger {
    /// The stored schedule to write; none when the update names no trigger or only routing.
    pub schedule: Option<crate::scheduled_tasks::StoredSchedule>,
    pub preserve_webhook_filters: bool,
    pub preserve_webhook_dedupe: bool,
    pub webhook_secret: Option<Option<String>>,
    pub webhook_signature_secret_ref: Option<Option<String>>,
    pub webhook_routing_patch: Option<crate::scheduled_tasks::WebhookRoutingPatch>,
}

/// What a scheduled task keeps of who makes it: the model, runtime mode and folder of its runs
/// (no folder: the project's), and the project it is made from.
#[derive(Default)]
pub struct ScheduleCreator {
    pub model_selection: Option<goat2_contracts::ModelSelection>,
    pub runtime_mode: Option<goat2_contracts::RuntimeMode>,
    pub cwd: Option<String>,
    pub project_id: Option<String>,
    /// Not the owner nor an agent of theirs, or nobody can say.
    pub is_outside: bool,
}

/// Converts a `schedule.update` trigger (moved out of goat2-host-core `schedule_writes.rs`) against
/// the task's `existing` schedule. A webhook trigger keeps omitted filters and dedupe and clears the
/// signature when it is omitted or null; a routing-only trigger (B-06) leaves the stored trigger,
/// signature included, as it is, and its routing fields become a patch the service applies under
/// its lock; an omitted `mcp_event` / `thread_event` filter keeps the stored one ([update_trigger]).
pub fn schedule_update_trigger(
    trigger: Option<&crate::mcp::schedule::ScheduleTriggerInput>,
    existing: &crate::scheduled_tasks::StoredSchedule,
) -> ScheduleUpdateTrigger {
    let Some(trigger) = trigger else {
        return ScheduleUpdateTrigger::default();
    };
    let webhook_routing_patch = webhook_routing_patch(trigger);
    if trigger.is_routing_only() {
        return ScheduleUpdateTrigger {
            webhook_routing_patch,
            ..Default::default()
        };
    }
    let (schedule, secret, secret_ref) = update_trigger(trigger, existing);
    let is_webhook = trigger.kind == crate::mcp::schedule::ScheduleTriggerKind::Webhook;
    let signature_cleared = is_webhook && !matches!(trigger.signature, Some(Some(_)));
    let (webhook_secret, webhook_signature_secret_ref) = if signature_cleared {
        (Some(None), Some(None))
    } else {
        (secret.map(Some), secret_ref.map(Some))
    };
    ScheduleUpdateTrigger {
        schedule: Some(schedule),
        preserve_webhook_filters: is_webhook && trigger.filters.is_none(),
        preserve_webhook_dedupe: is_webhook && trigger.dedupe.is_none(),
        webhook_secret,
        webhook_signature_secret_ref,
        webhook_routing_patch,
    }
}

/// `schedule.test_filter` (B-06): dry-runs a webhook task's admission on a sample without
/// recording a delivery or firing anything. `caller_project_id` scopes saved tasks;
/// `caller_thread_id` stands in for the bound thread of an unsaved `post` preview.
pub async fn run_schedule_test_filter(
    service: &crate::scheduled_tasks::ScheduledTaskService,
    caller_project_id: &str,
    caller_thread_id: &str,
    args: crate::mcp::schedule::ScheduleTestFilterArgs,
    classifier: Option<
        std::sync::Arc<dyn crate::scheduled_tasks::semantic_filter::EventClassifier>,
    >,
) -> crate::api::SurfaceResult {
    use crate::api::{ErrorCode, SurfaceResult};
    use crate::scheduled_tasks::webhook_dry_run::{
        DryRunInput, WebhookSample, dry_run, sample_delivery,
    };
    use crate::scheduled_tasks::{StoredSchedule, StoredWebhookDeliveryMode, StoredWebhookRouting};
    let invalid =
        |msg: String| SurfaceResult::err(ErrorCode::InvalidRequest, "invalid_params", msg, false);
    if let Err(msg) = crate::mcp::schedule::validate_test_filter(&args) {
        return invalid(msg);
    }
    let (mut filters, mut routing, mut prompt, mut bound, task_id, saved_signature_header) =
        match args.scheduled_task_id.as_deref() {
            None => (
                Vec::new(),
                StoredWebhookRouting::default(),
                String::new(),
                None,
                None,
                None,
            ),
            Some(id) => {
                let task = match service.get_task(id) {
                    Ok(Some(task)) => task,
                    Ok(None) => {
                        return schedule_error_to_surface(
                            crate::scheduled_tasks::ScheduleError::NotFound(format!(
                                "scheduled task '{id}' not found"
                            )),
                        );
                    }
                    Err(error) => return schedule_error_to_surface(error),
                };
                if let Err(error) = task.check_caller(Some(caller_project_id)) {
                    return schedule_error_to_surface(error);
                }
                let StoredSchedule::Webhook {
                    filters, signature, ..
                } = &task.schedule
                else {
                    return invalid(format!("scheduled task '{id}' is not a webhook task"));
                };
                let routing = match service.webhook_routing(id) {
                    Ok(routing) => routing.unwrap_or_default(),
                    Err(error) => return schedule_error_to_surface(error),
                };
                (
                    filters.clone().unwrap_or_default(),
                    routing,
                    task.prompt.clone(),
                    task.bound_thread_id.clone(),
                    Some(task.id.clone()),
                    signature.as_ref().map(|s| s.header.clone()),
                )
            }
        };
    if let Some(list) = &args.filters {
        filters = list.iter().map(convert_webhook_filter).collect();
    }
    if let Some(filter) = &args.semantic_filter {
        routing.semantic_filter = Some(filter.to_stored());
    }
    if let Some(mode) = args.delivery_mode {
        routing.delivery_mode = mode.to_stored();
    }
    if let Some(text) = &args.prompt {
        prompt = text.clone();
    }
    if bound.is_none() && routing.delivery_mode == StoredWebhookDeliveryMode::Post {
        // An unbound preview posts as the caller's thread, as `bindToCurrentThread: true` would.
        bound = Some(caller_thread_id.to_owned());
    }
    let routing = match routing.validate_and_normalize(bound.as_deref()) {
        Ok(routing) => routing,
        Err(msg) => return invalid(msg),
    };
    let sample = WebhookSample {
        body: args.sample.body.clone(),
        headers: args.sample.headers.clone().unwrap_or_default(),
        query: args.sample.query.clone().unwrap_or_default(),
    };
    // Scrub like the live gateway: the inline signature header, else the saved task's.
    let signature_header = args.signature_header.clone().or(saved_signature_header);
    let delivery = sample_delivery(
        task_id.as_deref().unwrap_or("dry-run"),
        &sample,
        signature_header.as_deref(),
    );
    let report = dry_run(
        DryRunInput {
            filters: &filters,
            routing: &routing,
            prompt: &prompt,
            bound_thread_id: bound.as_deref(),
            sample: &delivery,
            evaluate_semantic_filter: args.evaluate_semantic_filter.unwrap_or(true),
        },
        classifier.as_deref(),
    )
    .await;
    SurfaceResult::ok(report)
}

pub fn convert_schedule_trigger(
    trigger: &crate::mcp::schedule::ScheduleTriggerInput,
) -> (
    crate::scheduled_tasks::StoredSchedule,
    Option<String>,
    Option<String>,
) {
    use crate::mcp::schedule::ScheduleTriggerKind;
    use crate::scheduled_tasks::{StoredSchedule, StoredWebhookDedupe, StoredWebhookSignature};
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
                scheme: s.scheme.clone(),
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
                .map(|list| list.iter().map(convert_webhook_filter).collect());
            (
                StoredSchedule::Webhook {
                    signature,
                    max_delivery_age_minutes: trigger.max_delivery_age_minutes.flatten(),
                    dedupe,
                    filters,
                    allow_checks_without_pull_request: trigger
                        .allow_checks_without_pull_request
                        .flatten(),
                    capture_mode: trigger.capture_mode.flatten(),
                },
                secret,
                secret_ref,
            )
        }
        ScheduleTriggerKind::McpEvent => {
            let filter = trigger
                .filter
                .as_ref()
                .and_then(Option::as_ref)
                .map(|filter| crate::scheduled_tasks::StoredMcpEventFilter {
                    method: filter.method.clone(),
                    uri_prefix: filter.uri_prefix.clone(),
                    payload: filter
                        .payload
                        .as_ref()
                        .map(|list| list.iter().map(convert_webhook_filter).collect()),
                });
            (
                StoredSchedule::McpEvent {
                    server: trigger.server.clone().unwrap_or_default(),
                    // validate_trigger requires an MCP kind before any write converts the trigger.
                    event_kind: match trigger.event_kind {
                        Some(crate::mcp::schedule::EventKindInput::Mcp(kind)) => kind,
                        _ => crate::scheduled_tasks::StoredMcpEventKind::Notification,
                    },
                    filter,
                },
                None,
                None,
            )
        }
        ScheduleTriggerKind::ThreadEvent => (
            StoredSchedule::ThreadEvent {
                // validate_trigger requires a thread kind before any write converts the trigger.
                event_kind: match trigger.event_kind {
                    Some(crate::mcp::schedule::EventKindInput::Thread(kind)) => kind,
                    _ => crate::scheduled_tasks::StoredThreadEventKind::ThreadCompleted,
                },
                filter: trigger
                    .filter
                    .as_ref()
                    .and_then(|o| o.as_ref())
                    .map(crate::mcp::schedule::thread_event_filter),
            },
            None,
            None,
        ),
        // validate_trigger requires a provider before any write converts the trigger; without one this
        // schedule fails the check every save makes.
        ScheduleTriggerKind::AppEvent => (
            crate::mcp::schedule::app_event_schedule(trigger)
                .unwrap_or(StoredSchedule::Interval { every_ms: 0 }),
            None,
            None,
        ),
    }
}

pub fn runtime_mode_rank(mode: &goat2_contracts::RuntimeMode) -> u8 {
    use goat2_contracts::RuntimeMode;
    match mode {
        RuntimeMode::ApprovalRequired | RuntimeMode::Unknown(_) => 0,
        RuntimeMode::AutoAcceptEdits => 1,
        RuntimeMode::Auto => 2,
        RuntimeMode::FullAccess => 3,
    }
}

pub fn normalize_runtime_mode(mode: &goat2_contracts::RuntimeMode) -> goat2_contracts::RuntimeMode {
    use goat2_contracts::RuntimeMode;
    match mode {
        RuntimeMode::Unknown(_) => RuntimeMode::ApprovalRequired,
        other => other.clone(),
    }
}

/// Validates and resolves a `thread.set_model` patch against `card`:
/// - refuses permission/Plan-mode option smuggling in `patch.options`, and
/// - preserves option-based Plan-mode flags across model switches when `interaction_mode` is unset.
pub fn resolve_thread_set_model_selection(
    card: &goat2_contracts::ThreadCard,
    patch: crate::api::ThreadModelSelectionPatch,
) -> Result<goat2_contracts::ModelSelection, String> {
    if let Some(opts) = &patch.options {
        let is_bad =
            |id: &str| crate::core::is_plan_mode_option_id(id) || is_plan_mode_option_id(id);
        let bad = match opts {
            crate::api::ThreadStartMcpOptions::List(list) => list
                .iter()
                .find(|opt| is_bad(&opt.id))
                .map(|opt| opt.id.as_str()),
            crate::api::ThreadStartMcpOptions::Map(map) => {
                map.keys().find(|id| is_bad(id)).map(String::as_str)
            }
        };
        if let Some(bad) = bad {
            return Err(format!(
                "modelSelection.options cannot modify interaction or permission mode option '{bad}'"
            ));
        }
    }
    let mut selection = patch.resolve_against(&card.engine.model_selection)?;
    if crate::core::is_plan_mode_card(card) && card.engine.interaction_mode.is_none() {
        let preserved: Vec<_> = card
            .engine
            .model_selection
            .options
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .filter(|opt| {
                crate::core::option_selects_plan_mode(opt)
                    || (is_plan_mode_option_id(&opt.id)
                        && matches!(
                            &opt.value,
                            goat2_contracts::ProviderOptionSelectionValue::Text(v)
                                if is_plan_mode_key(v)
                        ))
            })
            .cloned()
            .collect();
        if !preserved.is_empty() {
            let target = selection.options.get_or_insert_with(Vec::new);
            for opt in preserved {
                if !target.iter().any(|existing| existing.id == opt.id) {
                    target.push(opt);
                }
            }
        }
    }
    Ok(selection)
}

/// What `schedule.create` refuses before any gate, here and from another machine.
pub fn schedule_create_refusal(
    args: &crate::mcp::schedule::ScheduleCreateArgs,
) -> Option<crate::api::SurfaceResult> {
    if let Err(msg) = crate::mcp::schedule::validate_create(args) {
        return Some(crate::api::SurfaceResult::err(
            crate::api::ErrorCode::InvalidRequest,
            "invalid_params",
            msg,
            false,
        ));
    }
    None
}

/// What `schedule.update` refuses before any gate, here and from another machine.
pub fn schedule_update_refusal(
    args: &crate::mcp::schedule::ScheduleUpdateArgs,
) -> Option<crate::api::SurfaceResult> {
    if let Err(msg) = crate::mcp::schedule::validate_update(args) {
        return Some(crate::api::SurfaceResult::err(
            crate::api::ErrorCode::InvalidRequest,
            "invalid_params",
            msg,
            false,
        ));
    }
    None
}

/// What the owner refuses when another machine creates or changes a schedule: a webhook or a
/// webhook signature (its secret must never be carried to another machine; the caller checks
/// the same in `remote_symmetry`). Webhook routines are made on the machine that receives them.
pub fn peer_schedule_webhook_refusal(
    trigger: Option<&crate::mcp::schedule::ScheduleTriggerInput>,
) -> Option<crate::api::SurfaceResult> {
    trigger
        .is_some_and(|t| t.kind.is_event_driven() || t.signature.is_some())
        .then(|| {
            crate::api::SurfaceResult::err(
                crate::api::ErrorCode::InvalidRequest,
                "invalid_params",
                "webhook and app event schedules are not created or changed from another machine",
                false,
            )
        })
}
