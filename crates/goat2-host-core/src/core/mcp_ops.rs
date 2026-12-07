//! The 11 Part 1 MCP paths' effects ([McpHost] for [Host]). Authority comes from the caller
//! (token -> thread -> active run): a thread may only send to, read, wait on and stop its own
//! children; a worker may not start children (depth 1); a parent runs up to its configured
//! concurrent child budget (default `DEFAULT_MAX_CHILDREN_PER_PARENT` = 32).

use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::limits::{
    BLOB_THRESHOLD_BYTES, NEEDS_YOU_SUMMARY_MAX_CHARS, REQUEST_CONTEXT_MAX_CHARS,
};
use goat2_contracts::text::clamp_chars;
use goat2_contracts::{
    ChildStarted, EngineConfig, InputSource, ItemId, LogEvent, ParentRef,
    REQUEST_SECRET_DEFAULT_TIMEOUT_MS, RequestId, RequestKind, RequestOpened, RequestOrigin,
    RequestOutcome, RequestResolved, RequestSecret, RequestSecretDelivery, RequestSecretInput,
    SecretDelivery, SecretRequestKind, SecretRequestKindKnown, StartMode, ThreadCard, ThreadId,
    ThreadKind, ThreadStatus, UserNotified,
};
use serde_json::json;

use super::actor::{InputAck, Msg, NewInput};
use super::commands::{NewThread, ask};
use super::{ChildOutcome, Host};
use crate::api::{
    AskKind, Caller, DecisionRequestArgs, ErrorCode, Handoff, HandoffObservation,
    HandoffWithdrawArgs, HtmlListArgs, HtmlRenderArgs, ListDetail, McpGrant, McpHost, NextCall,
    ProjectListArgs, QueuedRunStartArgs, ReportResultArgs, RequestAskArgs, SurfaceError,
    SurfaceResult, TaskCancelArgs, TaskReadArgs, ThreadListArgs, ThreadReadArgs, ThreadSearchArgs,
    ThreadSendArgs, ThreadStartMcpInput, ThreadStopArgs, ThreadUnwatchArgs, ThreadWaitArgs,
    UserSendArgs, WorkspaceListArgs, WorkspaceReadArgs, WorkspaceSearchArgs, WorkspaceWriteArgs,
};
use crate::mcp::outbound::MCP_LIST_PAGE_MAX_BYTES;
use crate::util::new_id;

#[cfg(test)]
type PromotionRaceHook = (ThreadId, Box<dyn FnOnce() + Send>);
#[cfg(test)]
static PROMOTION_RACE_HOOK: std::sync::Mutex<Option<PromotionRaceHook>> =
    std::sync::Mutex::new(None);

#[cfg(test)]
fn run_promotion_race_hook(child: &ThreadId) {
    let hook = {
        let mut slot = PROMOTION_RACE_HOOK.lock().unwrap();
        if slot.as_ref().is_some_and(|(id, _)| id == child) {
            slot.take()
        } else {
            None
        }
    };
    if let Some((_, hook)) = hook {
        hook();
    }
}

fn mcp_command_key(caller: &Caller, path: &str, id: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(
        serde_json::to_vec(&(caller.thread_id.as_str(), path, id)).expect("serializable key"),
    );
    format!(
        "mcp-{}",
        digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    )
}

/// Closes a newly-opened waiting secret card if the `handoff.create` future is dropped before it
/// settles (v1 `SecretRequestTool.ts:194-199` `closeCard` on exit).
struct CloseSecretOnDrop<'a> {
    host: &'a Host,
    thread_id: &'a ThreadId,
    request_id: &'a RequestId,
    armed: bool,
}

impl Drop for CloseSecretOnDrop<'_> {
    fn drop(&mut self) {
        if self.armed {
            super::secret_ledger::close_secret_request_if_open(
                self.host,
                self.thread_id,
                self.request_id,
                RequestOutcome::Cancel,
            );
        }
    }
}

// `outside_client_for_caller`, `is_plan_mode_key` and `is_plan_mode_option_id` live in goat2-host-ports (PART_HOT
// Wave 2 W2-ports): the MCP router checks external clients and Plan mode with them.
pub(crate) use goat2_host_ports::core::mcp_ops::outside_client_for_caller;

fn caller_bot_memory_scope(host: &Host, caller: &Caller) -> crate::memory::access::BotMemoryScope {
    let Some(card) = host.inner.store.card(&caller.thread_id) else {
        // Fail closed if a Bot/Worker caller's card cannot be loaded.
        return crate::memory::access::BotMemoryScope {
            bot_id: None,
            exclude_shared_memory: matches!(caller.kind, ThreadKind::Bot | ThreadKind::Worker),
        };
    };
    match super::actor::resolve_owning_bot_status(host, &card) {
        super::actor::OwningBotResolution::Found(bot) => {
            crate::memory::access::BotMemoryScope::for_bot(
                bot.bot_id.as_str(),
                !crate::bot::capabilities::effective_thread_capabilities(host, &caller.thread_id)
                    .personal_memory,
            )
        }
        super::actor::OwningBotResolution::OrphanedBot => {
            // Fail closed for orphaned/deleted bot threads or workers whose bot lineage no longer
            // resolves to a live BotProfile.
            crate::memory::access::BotMemoryScope {
                bot_id: None,
                exclude_shared_memory: true,
            }
        }
        super::actor::OwningBotResolution::NotABot => {
            crate::memory::access::BotMemoryScope::default()
        }
    }
}

fn isolated_memory_denial(host: &Host, caller: &Caller) -> Option<SurfaceResult> {
    (!crate::bot::capabilities::personal_memory_access(host, &caller.thread_id)).then(|| {
        err(
            ErrorCode::PermissionDenied,
            "capability_denied",
            "This thread cannot access personal memory.",
        )
    })
}

fn history_denial(host: &Host, caller: &Caller, target: &ThreadId) -> Option<SurfaceError> {
    (outside_client_for_caller(caller).is_none()
        && &caller.thread_id != target
        && !crate::bot::capabilities::effective_thread_capabilities(host, &caller.thread_id)
            .history)
        .then(|| {
            SurfaceError::new(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This thread cannot read other conversation history.",
                false,
            )
        })
}

fn command_surface(reply: crate::api::CommandReply) -> SurfaceResult {
    match reply {
        Ok(value) => SurfaceResult::ok(value),
        Err(error) => SurfaceError {
            code: error.code,
            reason: error.reason,
            message: error.message,
            retryable: error.retryable,
            details: error.details,
        }
        .into(),
    }
}

fn err(code: ErrorCode, reason: &str, message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(code, reason, message, false)
}

/// Whether a thread's fold has nothing in flight for a reply wait: no run, and no input queued,
/// held for a resend, steering, steered, or starting a run.
fn fold_is_idle(fold: &goat2_contracts::Fold) -> bool {
    fold.active_run_id.is_none()
        && fold.queued_inputs.is_empty()
        && fold.held_inputs.is_empty()
        && fold.pending_steers.is_empty()
        && fold.steered_inputs.is_empty()
        && fold.starting_input_ids.is_empty()
}

fn internal(e: impl std::fmt::Display) -> SurfaceResult {
    err(ErrorCode::Internal, "internal", e.to_string())
}

/// A target actor's refusal of a `thread.send` (local or from a peer): an argument it could not
/// take is `invalid_params` / `invalid_request` / `payload_too_large` (nothing was written and the
/// thread still takes sends); anything else is `thread_not_sendable`.
pub(crate) fn thread_send_refusal(r: crate::core::actor::Refusal) -> SurfaceResult {
    use crate::api::Reason;
    match r.code {
        Reason::InvalidParams => err(ErrorCode::InvalidRequest, "invalid_params", r.message),
        Reason::InvalidRequest => err(ErrorCode::InvalidRequest, "invalid_request", r.message),
        Reason::PayloadTooLarge => err(ErrorCode::InvalidRequest, "payload_too_large", r.message),
        Reason::BrainFenced => err(ErrorCode::FailedPrecondition, "brain_fenced", r.message),
        _ => err(ErrorCode::Conflict, "thread_not_sendable", r.message),
    }
}

fn authorize_project_creator(caller: &Caller) -> Result<(), Box<SurfaceError>> {
    if caller.kind == ThreadKind::Bot {
        Ok(())
    } else {
        Err(Box::new(SurfaceError::new(
            ErrorCode::PermissionDenied,
            "bots_only",
            "Only bots can create projects",
            false,
        )))
    }
}

fn authorize_project_updater(caller: &Caller) -> Result<(), Box<SurfaceError>> {
    if caller.kind == ThreadKind::Bot {
        Ok(())
    } else {
        Err(Box::new(SurfaceError::new(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "Only bots can update projects",
            false,
        )))
    }
}

/// The error inside an ownership refusal (ownership checks only return errors).
fn refusal(result: Box<SurfaceResult>) -> SurfaceError {
    match *result {
        SurfaceResult::Error { error } => error,
        _ => unreachable!("ownership checks only return errors"),
    }
}

fn outcome_json(o: &ChildOutcome) -> serde_json::Value {
    json!({
        "childThreadId": o.child_thread_id,
        "childRunId": o.child_run_id,
        "status": o.status,
        "summary": o.summary,
        "cursor": o.cursor,
    })
}

/// The thread an attachment call acts on: always the caller's own (an absent `threadId` or the
/// caller's). Any other thread, a child included, is not_available: moving an upload between
/// threads would take two thread locks, which the upload lock order forbids (lane E).
fn attachment_target(
    host: &Host,
    caller: &Caller,
    thread: Option<&ThreadId>,
) -> Result<ThreadId, Box<SurfaceError>> {
    if thread.is_some_and(|t| t != &caller.thread_id) {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::Unavailable,
            "not_available",
            "Attachments can be sent only to the calling thread; other threads are not available yet",
            false,
        )));
    }
    if host.inner.store.card(&caller.thread_id).is_none() {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::NotFound,
            "thread_not_found",
            "calling thread not found",
            false,
        )));
    }
    Ok(caller.thread_id.clone())
}

const SUMMARY_LINE_MAX_CHARS: usize = 160;
/// Tries a reply inbox watch makes to read a thread log that fails (backing off 2, 4, 8 and 16 s)
/// before it files a `failed` delivery saying the reply could not be followed.
const INBOX_WATCH_ATTEMPTS: u32 = 5;
/// Initial and capped exponential backoff between remote Pen 2 `thread.wait` retries while a
/// remote thread is waiting in `needs_human`, preventing zero-backoff WS handshake hot-loops.
const REMOTE_MAILBOX_NEEDS_HUMAN_BACKOFF_INITIAL: Duration = Duration::from_secs(2);
const REMOTE_MAILBOX_NEEDS_HUMAN_BACKOFF_MAX: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug)]
struct RemoteMailboxWatchConfig {
    max_total: Duration,
    needs_human_initial_backoff: Duration,
    needs_human_max_backoff: Duration,
}

struct RemoteMailboxWatchTarget<'a> {
    peer_host: &'a str,
    peer_id: &'a str,
    remote_thread: &'a ThreadId,
    remote_input: &'a goat2_contracts::InputId,
    after_seq: u64,
    cfg: RemoteMailboxWatchConfig,
}

async fn run_remote_external_mailbox_watch_loop<F, Fut>(
    host: &Host,
    target: RemoteMailboxWatchTarget<'_>,
    mut poll_once: F,
) where
    F: FnMut(u64) -> Fut,
    Fut: std::future::Future<Output = SurfaceResult>,
{
    let started = tokio::time::Instant::now();
    let mut cursor_seq = target.after_seq;
    let initial_backoff = target
        .cfg
        .needs_human_initial_backoff
        .min(target.cfg.needs_human_max_backoff);
    let max_backoff = target.cfg.needs_human_max_backoff.max(initial_backoff);
    let mut needs_human_backoff = initial_backoff;

    while started.elapsed() < target.cfg.max_total {
        if host.is_shutting_down() {
            break;
        }
        if !host
            .inner
            .external_mailboxes
            .has_live_peer_async(
                target.peer_id.to_owned(),
                crate::core::external_mailbox::now_unix_ms(),
            )
            .await
            .unwrap_or(false)
        {
            break;
        }
        let result = poll_once(cursor_seq).await;
        match result {
            SurfaceResult::Ok { value, .. } => {
                let outcome = value["outcome"].as_str().unwrap_or("");
                if let Some(next) = value["nextAfterSeq"].as_u64() {
                    cursor_seq = cursor_seq.max(next);
                }
                match outcome {
                    "replied" | "failed" => {
                        let kind = if outcome == "failed" {
                            crate::api::MailboxMessageKind::Error
                        } else {
                            crate::api::MailboxMessageKind::Reply
                        };
                        let raw_text = value["replyText"]
                            .as_str()
                            .or_else(|| value["reason"].as_str())
                            .unwrap_or("");
                        let text = crate::core::external_mailbox::truncate_utf8(
                            if raw_text.is_empty() {
                                "(empty reply)"
                            } else {
                                raw_text
                            },
                            crate::core::external_mailbox::MAILBOX_MAX_MESSAGE_BYTES,
                        );
                        let dedup_key = crate::core::external_mailbox::auto_reply_dedup_key(
                            target.peer_host,
                            target.remote_thread.as_str(),
                            target.remote_input.as_str(),
                        );
                        match host
                            .inner
                            .external_mailboxes
                            .send_async(
                                target.peer_id.to_owned(),
                                target.remote_thread.as_str().to_owned(),
                                target.peer_host.to_owned(),
                                kind,
                                text,
                                Some(target.remote_input.as_str().to_owned()),
                                Some(dedup_key),
                                None,
                                crate::core::external_mailbox::now_unix_ms(),
                            )
                            .await
                        {
                            Ok(_)
                            | Err(crate::core::external_mailbox::MailboxError::NotFound(_)) => {}
                            Err(err) => {
                                tracing::warn!(
                                    peer_id = %target.peer_id,
                                    peer_host = %target.peer_host,
                                    thread_id = target.remote_thread.as_str(),
                                    input_id = target.remote_input.as_str(),
                                    error = ?err,
                                    "failed to auto-mirror remote reply into external mailbox"
                                );
                            }
                        }
                        break;
                    }
                    "still_running" => {
                        needs_human_backoff = initial_backoff;
                    }
                    "needs_human" => {
                        let remaining = target.cfg.max_total.saturating_sub(started.elapsed());
                        if remaining.is_zero() || host.is_shutting_down() {
                            break;
                        }
                        let sleep_for = needs_human_backoff.min(remaining);
                        if !sleep_for.is_zero() {
                            tokio::time::sleep(sleep_for).await;
                        }
                        needs_human_backoff =
                            needs_human_backoff.saturating_mul(2).min(max_backoff);
                    }
                    _ => break,
                }
            }
            SurfaceResult::NeedsHuman { .. } => {
                let remaining = target.cfg.max_total.saturating_sub(started.elapsed());
                if remaining.is_zero() || host.is_shutting_down() {
                    break;
                }
                let sleep_for = needs_human_backoff.min(remaining);
                if !sleep_for.is_zero() {
                    tokio::time::sleep(sleep_for).await;
                }
                needs_human_backoff = needs_human_backoff.saturating_mul(2).min(max_backoff);
            }
            SurfaceResult::Error { .. } => break,
        }
    }
}
const SUMMARY_MODEL_MAX_CHARS: usize = 80;
const SUMMARY_BRANCH_MAX_CHARS: usize = 120;
/// Room a `child.started` or `input.accepted` line needs besides its task text (ids, keys,
/// field names), so a task that passes `thread.start`'s check also fits both lines.
const TASK_LOG_LINE_ROOM: usize = 1024;

/// Return the first non-empty trimmed line of `text`, capped cleanly to `max_chars` characters.
fn compact_single_line(text: &str, max_chars: usize) -> Option<String> {
    let first = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    if first.chars().count() <= max_chars {
        return Some(first.to_owned());
    }
    let keep = max_chars.saturating_sub(1);
    let prefix: String = first.chars().take(keep).collect();
    Some(format!("{}…", prefix.trim_end()))
}

/// v1 `OrchestratorMcpThreadFoldState` (`"attention"` | `"working"` | `"finished"`).
fn thread_fold_state(card: &ThreadCard, busy: bool) -> &'static str {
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
fn thread_summary_json(card: &ThreadCard, busy: bool) -> serde_json::Value {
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
fn thread_full_json(card: &ThreadCard, busy: bool) -> serde_json::Value {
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
fn project_summary_json(project: &goat2_contracts::Project) -> serde_json::Value {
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
fn card_json(card: &ThreadCard) -> serde_json::Value {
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

fn inventory_error(error: crate::worktree::inventory::InventoryError) -> SurfaceResult {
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

fn schedule_error_to_surface(error: crate::scheduled_tasks::ScheduleError) -> SurfaceResult {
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

fn convert_notification_policy(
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

fn convert_schedule_trigger(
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

fn derive_schedule_title(prompt: &str) -> String {
    let first = prompt
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("Scheduled task");
    clamp_chars(first, 80)
}

fn runtime_mode_rank(mode: &goat2_contracts::RuntimeMode) -> u8 {
    use goat2_contracts::RuntimeMode;
    match mode {
        RuntimeMode::ApprovalRequired | RuntimeMode::Unknown(_) => 0,
        RuntimeMode::AutoAcceptEdits => 1,
        RuntimeMode::Auto => 2,
        RuntimeMode::FullAccess => 3,
    }
}

fn normalize_runtime_mode(mode: &goat2_contracts::RuntimeMode) -> goat2_contracts::RuntimeMode {
    use goat2_contracts::RuntimeMode;
    match mode {
        RuntimeMode::Unknown(_) => RuntimeMode::ApprovalRequired,
        other => other.clone(),
    }
}

impl Host {
    /// Host-authoritative check for whether `thread_id` is currently in read-only Plan mode.
    /// Always false while Plan is off (HostOptions::plan_mode_enabled): a thread saved in Plan runs as default.
    pub fn is_thread_in_plan_mode(&self, thread_id: &ThreadId) -> bool {
        if !self.inner.opts.plan_mode_enabled {
            return false;
        }
        let Some(card) = self.inner.store.card(thread_id) else {
            return false;
        };
        self.supplied_card_in_plan_mode(&card)
    }

    /// Evaluate the exact card being served, without reloading its fold from the store.
    pub(crate) fn supplied_card_in_plan_mode(&self, card: &ThreadCard) -> bool {
        if !self.inner.opts.plan_mode_enabled {
            return false;
        }
        if let Some(mode) = &card.engine.interaction_mode {
            return !matches!(mode, goat2_contracts::ProviderInteractionMode::Default);
        }
        if crate::core::is_plan_mode_card(card) {
            return true;
        }
        self.inner
            .providers
            .instance_launch_args_is_plan_mode(&card.engine.provider_instance_id)
    }

    /// `is_plan_mode_card` under the host switch: false for every card while Plan is off.
    pub(crate) fn card_in_plan_mode(&self, card: &ThreadCard) -> bool {
        self.inner.opts.plan_mode_enabled && crate::core::is_plan_mode_card(card)
    }

    /// Writes commit only while the caller's run is still the thread's active run (the MCP
    /// layer checks the caller once at admission; this fences a call that outlived its run).
    pub(crate) async fn fence(
        &self,
        caller: &Caller,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>, Box<SurfaceResult>> {
        // Held through the commit: the actor ends the run under the same lock.
        let guard = self.fence_lock(&caller.thread_id).lock_owned().await;
        if let Some(remote) = crate::auth::active_remote_mcp() {
            if !self.inner.remote_mcp.config().enabled
                || caller.thread_id.as_str() != format!("client:remote:{}", remote.grant_id)
            {
                return Err(Box::new(err(
                    ErrorCode::Unauthenticated,
                    "token_revoked",
                    "Remote MCP Connect has been disabled or revoked.",
                )));
            }
            return Ok(guard);
        }
        if let Some(client) = outside_client_for_caller(caller) {
            if !self.inner.client_tokens.is_active(&client.token_id) {
                return Err(Box::new(err(
                    ErrorCode::Unauthenticated,
                    "token_revoked",
                    "This GOAT MCP client token has been revoked or expired.",
                )));
            }
            return Ok(guard);
        }
        let active = self
            .runtime_of(&caller.thread_id)
            .and_then(|rt| rt.active_run);
        if active.as_ref() != Some(&caller.run_id) {
            return Err(Box::new(err(
                ErrorCode::FailedPrecondition,
                "no_active_run",
                "the calling run has ended, so nothing was written",
            )));
        }
        // The Pool's main bot writes only under this machine's quorum-confirmed brain fence.
        if caller.kind == ThreadKind::Bot
            && let Err(why) = crate::bot::output_allowed(self, &caller.thread_id).await
        {
            return Err(Box::new(err(
                ErrorCode::FailedPrecondition,
                "brain_fenced",
                why,
            )));
        }
        Ok(guard)
    }

    fn authorize_worktree_remover(&self, caller: &Caller) -> Result<(), Box<SurfaceError>> {
        let card = self.inner.store.card(&caller.thread_id).ok_or_else(|| {
            Box::new(SurfaceError::new(
                ErrorCode::NotFound,
                "thread_not_found",
                "calling thread not found",
                false,
            ))
        })?;
        if !matches!(
            card.engine.runtime_mode,
            goat2_contracts::RuntimeMode::FullAccess
        ) {
            return Err(Box::new(SurfaceError::new(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "Worktree removal requires full-access runtime mode",
                false,
            )));
        }
        Ok(())
    }

    /// Lend the caller run's slot while it waits on a child or person approval (see sched::RunSlot::park).
    pub(crate) fn park_caller(&self, caller: &Caller) -> Option<super::sched::Parked> {
        let rt = self.runtime_of(&caller.thread_id)?;
        if rt.active_run.as_ref() != Some(&caller.run_id) {
            return None;
        }
        rt.run_slot.map(|slot| slot.park())
    }

    /// The whole log of a thread (keyed retries only; runs in spawn_blocking). A read failure
    /// is an error: a keyed write must not run when it cannot tell whether it already ran.
    pub(crate) async fn whole_log(
        &self,
        thread: &ThreadId,
    ) -> Result<Vec<goat2_contracts::LogLine>, Box<SurfaceResult>> {
        let store = self.inner.store.clone();
        let thread = thread.clone();
        let read = tokio::task::spawn_blocking(move || store.read_after(&thread, 0)).await;
        let failure = match read {
            Ok(Ok(lines)) => return Ok(lines),
            Ok(Err(e)) => e.to_string(),
            Err(e) => e.to_string(),
        };
        Err(Box::new(SurfaceResult::err(
            ErrorCode::Unavailable,
            "log_unreadable",
            format!(
                "cannot read the thread log to check the key, so nothing was written: {failure}"
            ),
            true,
        )))
    }

    /// An earlier input to `thread` with this clientRequestId, from its whole log.
    pub(crate) async fn input_with_key(
        &self,
        thread: &ThreadId,
        key: &str,
    ) -> Result<Option<goat2_contracts::InputId>, Box<SurfaceResult>> {
        Ok(self
            .whole_log(thread)
            .await?
            .into_iter()
            .find_map(|l| match l.event {
                LogEvent::InputAccepted(i) if i.client_request_id == key => Some(i.input_id),
                _ => None,
            }))
    }

    fn is_caller_run_active(&self, caller: &Caller) -> bool {
        self.runtime_of(&caller.thread_id)
            .and_then(|rt| {
                (!rt.stopping && rt.fenced.is_none())
                    .then_some(rt.active_run)
                    .flatten()
            })
            .as_ref()
            == Some(&caller.run_id)
    }

    async fn resolved_secret_outcome(
        &self,
        thread_id: &ThreadId,
        request_id: &RequestId,
    ) -> Result<Option<RequestOutcome>, Box<SurfaceResult>> {
        if self.inner.store.fold(thread_id).is_some_and(|f| {
            f.open_requests
                .iter()
                .any(|r| r.request_id == *request_id && r.kind == RequestKind::Secret)
        }) {
            return Ok(None);
        }
        let lines = self.whole_log(thread_id).await?;
        Ok(lines.iter().rev().find_map(|l| match &l.event {
            LogEvent::RequestResolved(r) if r.request_id == *request_id => Some(r.outcome.clone()),
            _ => None,
        }))
    }

    async fn wait_for_secret_answer_confirm(
        &self,
        thread_id: &ThreadId,
        request_id: &RequestId,
        secret_rx: &mut tokio::sync::broadcast::Receiver<Option<ThreadId>>,
    ) {
        while self.has_in_flight_secret_answer(thread_id, request_id) {
            match secret_rx.recv().await {
                Ok(Some(_)) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Ok(None) | Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    }

    async fn finish_secret_handoff(
        &self,
        caller: &Caller,
        request_id: &RequestId,
        delivery: Option<SecretDelivery>,
        outcome: &RequestOutcome,
    ) -> SurfaceResult {
        let thread_id = &caller.thread_id;
        let _vault_fence =
            if *outcome == RequestOutcome::Saved && outside_client_for_caller(caller).is_none() {
                let permit = self.inner.memory.send_fence_read().await;
                if !crate::bot::capabilities::effective_thread_capabilities(self, thread_id)
                    .personal_vaults
                {
                    return err(
                        ErrorCode::PermissionDenied,
                        "capability_denied",
                        "This thread cannot access personal vaults.",
                    );
                }
                Some(permit)
            } else {
                None
            };
        match outcome {
            RequestOutcome::Saved => {
                let Some(secrets) = self.secret_requests() else {
                    return err(
                        ErrorCode::Internal,
                        "orchestration_error",
                        "The user saved the secret, but the secret store is not available.",
                    );
                };
                if delivery == Some(SecretDelivery::File) {
                    return match secrets.save_to_file(thread_id, request_id).await {
                        Ok(path) => SurfaceResult::ok(json!({
                            "status": "saved",
                            "requestId": request_id,
                            "file": path.to_string_lossy(),
                        })),
                        Err(e) => err(ErrorCode::Internal, "orchestration_error", e.to_string()),
                    };
                }
                match secrets.saved_ref(thread_id, request_id) {
                    Some(secret_ref) => SurfaceResult::ok(json!({
                        "status": "saved",
                        "requestId": request_id,
                        "secretRef": secret_ref.as_str(),
                    })),
                    None => err(
                        ErrorCode::Internal,
                        "orchestration_error",
                        "The user saved the secret, but it could not be read. Ask again with a new clientRequestId.",
                    ),
                }
            }
            RequestOutcome::Decline => SurfaceResult::ok(json!({
                "status": "declined",
                "note": "The user declined. Do not ask in chat or another way; explain what is blocked and continue without it.",
            })),
            RequestOutcome::Expired => SurfaceResult::ok(json!({
                "status": "timed_out",
                "note": "No answer in time. Do not ask in chat; ask again with a new clientRequestId only if the secret is still needed.",
            })),
            _ => SurfaceResult::ok(json!({
                "status": "cancelled",
                "note": "The card closed. Ask again with a new clientRequestId only if the secret is still needed.",
            })),
        }
    }

    /// The caller's own child, or a refusal.
    /// card.parent is immutable; a future reparent must hold the old parent's fence lock.
    fn own_child(
        &self,
        caller: &Caller,
        child: &ThreadId,
    ) -> Result<ThreadCard, Box<SurfaceResult>> {
        let card = self.readable_local_thread(child)?;
        if card.parent.as_ref().map(|p| &p.thread_id) != Some(&caller.thread_id) {
            return Err(Box::new(err(
                ErrorCode::PermissionDenied,
                "not_your_child",
                "a thread may only act on its own children",
            )));
        }
        Ok(card)
    }

    pub(crate) fn is_owned_child_or_launch(
        &self,
        caller_thread_id: &ThreadId,
        card: &ThreadCard,
    ) -> bool {
        let is_child = card.parent.as_ref().map(|p| &p.thread_id) == Some(caller_thread_id);
        let is_local_launch = self
            .inner
            .remote_dispatch
            .is_local_launch_of(caller_thread_id, &card.id);
        let is_launched_by = card.launched_by.as_ref().is_some_and(|l| {
            l.environment_id.is_none() && l.thread_id.as_str() == caller_thread_id.as_str()
        });
        is_child || is_local_launch || is_launched_by
    }

    pub(crate) fn own_child_or_launch(
        &self,
        caller: &Caller,
        target: &ThreadId,
    ) -> Result<ThreadCard, Box<SurfaceResult>> {
        let card = self.readable_local_thread(target)?;
        if outside_client_for_caller(caller).is_some() {
            return Ok(card);
        }
        if !self.is_owned_child_or_launch(&caller.thread_id, &card) {
            return Err(Box::new(err(
                ErrorCode::PermissionDenied,
                "not_your_child",
                "a thread may only act on its own children",
            )));
        }
        Ok(card)
    }

    /// Any local thread: reads (`thread.read/status/wait/turn_diff`) reach every thread on this host as
    /// in GOAT 1 (docs/lanes/MCP-T3.md section 1), and so does `thread.send` within the caller's
    /// runtime mode; other writes keep [Self::own_child_or_launch].
    pub(crate) fn readable_local_thread(
        &self,
        target: &ThreadId,
    ) -> Result<ThreadCard, Box<SurfaceResult>> {
        self.inner.store.card(target).ok_or_else(|| {
            Box::new(err(
                ErrorCode::NotFound,
                "thread_not_found",
                format!("no thread {target}"),
            ))
        })
    }

    /// Waits for a run of `target` (`run`, else the active or next one) to end. Owned targets use
    /// [Self::wait_child]; any other is only watched, so its parent keeps the wake (MCP-T3 S1).
    async fn wait_run_end(
        &self,
        caller: &Caller,
        target: &ThreadId,
        run: Option<&goat2_contracts::RunId>,
        timeout_ms: Option<u64>,
    ) -> SurfaceResult {
        let owner = |c: ThreadCard| self.is_owned_child_or_launch(&caller.thread_id, &c);
        if outside_client_for_caller(caller).is_some()
            || self.inner.store.card(target).is_some_and(owner)
        {
            return self.wait_child(caller, target, timeout_ms).await;
        }
        let max = self.inner.opts.max_wait;
        let timeout = timeout_ms.map_or(max, |ms| Duration::from_millis(ms).min(max));
        // Subscribe first: a finish written later is in `live`, an earlier or dropped one in the log.
        let (mut live, _) = self.watch(target);
        let active = || self.inner.store.fold(target)?.active_run_id;
        let mut watch = crate::api::RunWatch::new(run.cloned().or_else(active));
        let mut check_log = watch.run.is_some();
        let (_guard, promotion) = self.register_inflight_wait(
            &caller.thread_id,
            &caller.run_id,
            super::wait_promotion::InflightWaitKind::RunEnd,
            None,
        );
        let covered = self.completion_wake_covered(&caller.thread_id, target, None);
        // Give up the run slot before any wait: the watched thread may need it to start.
        let parked = self.park_caller(caller);
        let deadline = tokio::time::Instant::now() + timeout;
        let watch_host = self.clone();
        let watch_target = target.clone();
        let mut wait = Box::pin(tokio::time::timeout(timeout, async move {
            let busy = || {
                watch_host
                    .runtime_of(&watch_target)
                    .is_some_and(|rt| rt.busy)
            };
            loop {
                let idle = !busy() && live.is_empty();
                if std::mem::take(&mut check_log) || idle {
                    let lines = watch_host.whole_log(&watch_target).await.ok();
                    let logged = lines.and_then(|l| watch.in_log(l));
                    if logged.is_some() || idle {
                        return logged;
                    }
                }
                match live.recv().await {
                    Ok(crate::api::ThreadLive::Line(line)) => match watch.line(&line.event) {
                        Some(finished) => return Some(finished),
                        None => continue,
                    },
                    Ok(_) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => check_log = true,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                }
            }
        }));
        let mut promoted = None;
        let ended = tokio::select! {
            biased;
            result = &mut wait => Some(result),
            signal = promotion => match signal {
                Ok(signal) => {
                    promoted = Some(signal);
                    None
                },
                Err(_) => Some((&mut wait).await),
            },
        };
        if promoted.is_some() && !covered {
            let host = self.clone();
            let caller_id = caller.thread_id.clone();
            let target_id = target.clone();
            self.spawn_background_wait(async move {
                if let Ok(Some(finished)) = wait.await
                    && matches!(
                        finished.outcome,
                        goat2_contracts::RunOutcome::Completed
                            | goat2_contracts::RunOutcome::Failed
                    )
                {
                    let result =
                        crate::api::run_watch_reply(&target_id, Some(Some(finished)), None);
                    host.wake_wait_completion(&caller_id, &target_id, result)
                        .await;
                }
            });
        }
        if let Some(parked) = parked {
            parked.resume().await;
        }
        if let Some(signal) = promoted {
            let mut value = json!({
                "released": "promoted_to_background",
                "backgroundReason": "queued_follow_up",
                "triggerInputId": signal.trigger_input_id,
                "threadId": target,
                "childStillRunning": self.runtime_of(target).is_some_and(|rt| rt.busy),
                "wakesOnCompletion": true,
                "backgroundDeadlineMs": deadline.saturating_duration_since(tokio::time::Instant::now()).as_millis() as u64,
                "next": "Answer the person's new message now; this thread will be woken with the result if it arrives within the original wait window.",
            });
            if covered {
                value
                    .as_object_mut()
                    .expect("promotion object")
                    .remove("backgroundDeadlineMs");
                value["next"] = json!(
                    "Answer the person's new message now; its result will wake this thread when it finishes."
                );
            }
            return SurfaceResult::ok(value);
        }
        let card = (self.inner.store.card(target)).map(|c| card_json(&self.with_fence(c)));
        SurfaceResult::ok(crate::api::run_watch_reply(
            target,
            ended.expect("promotion returned above").ok(),
            card,
        ))
    }

    /// Lines of `thread` after `after` (a reply wait's reads; runs in spawn_blocking).
    async fn log_after(
        &self,
        thread: &ThreadId,
        after: u64,
    ) -> Result<Vec<goat2_contracts::LogLine>, Box<SurfaceResult>> {
        let store = self.inner.store.clone();
        let id = thread.clone();
        let read = tokio::task::spawn_blocking(move || store.read_after(&id, after)).await;
        let failure = match read {
            Ok(Ok(lines)) => return Ok(lines),
            Ok(Err(e)) => e.to_string(),
            Err(e) => e.to_string(),
        };
        Err(Box::new(SurfaceResult::err(
            ErrorCode::Unavailable,
            "log_unreadable",
            format!("cannot read the thread log: {failure}"),
            true,
        )))
    }

    /// Adds `thread.send`'s `baselineSeq` to a send's result: the log sequence just before
    /// `input`'s `input.accepted` line, looked for after `from` first (a send reads only what it just
    /// wrote), then in the whole log. A log that cannot be read leaves `baselineUnavailable` with
    /// the reason instead; the send itself stands.
    pub(crate) async fn add_baseline(
        &self,
        value: &mut serde_json::Value,
        thread: &ThreadId,
        input: &goat2_contracts::InputId,
        from: u64,
    ) {
        let find = |lines: &[goat2_contracts::LogLine]| {
            lines.iter().find_map(|l| match &l.event {
                LogEvent::InputAccepted(a) if &a.input_id == input => Some(l.seq.saturating_sub(1)),
                _ => None,
            })
        };
        if from > 0
            && let Ok(lines) = self.log_after(thread, from).await
            && let Some(seq) = find(&lines)
        {
            value["baselineSeq"] = json!(seq);
            return;
        }
        let reason = match self.log_after(thread, 0).await {
            Ok(lines) => match find(&lines) {
                Some(seq) => {
                    value["baselineSeq"] = json!(seq);
                    return;
                }
                None => "the message's line was not found in the thread log".to_owned(),
            },
            Err(e) => match *e {
                SurfaceResult::Error { error } => error.message,
                _ => "the thread log could not be read".to_owned(),
            },
        };
        value["baselineUnavailable"] = json!(reason);
    }

    /// Reply mode of `thread.wait` (docs/lanes/goat2_mcp_reply_delivery.md S1): follows `target`'s
    /// log until the run that answers `after_seq` / `input` ends, a request it waits on is open,
    /// the thread is idle or `timeout` passes. It only watches: a parent keeps its child's wake.
    pub(crate) async fn wait_reply(
        &self,
        target: &ThreadId,
        after_seq: u64,
        input: Option<goat2_contracts::InputId>,
        return_reply: bool,
        timeout: Duration,
    ) -> Result<goat2_contracts::ThreadReplyWait, Box<SurfaceResult>> {
        self.wait_reply_until(target, after_seq, input, return_reply, timeout, false)
            .await
    }

    /// [Self::wait_reply]; with `settle_only` it ends only on the run end or dropped input (or the
    /// thread's deletion) and the timeout, never on an open request or an idle thread: the reply
    /// inbox's watch (S3) waits through a question someone answers later.
    pub(crate) async fn wait_reply_until(
        &self,
        target: &ThreadId,
        after_seq: u64,
        input: Option<goat2_contracts::InputId>,
        return_reply: bool,
        timeout: Duration,
        settle_only: bool,
    ) -> Result<goat2_contracts::ThreadReplyWait, Box<SurfaceResult>> {
        use crate::api::{ReplyWaitState, ThreadLive};
        use tokio::sync::broadcast::error::RecvError;
        // Subscribe first: a line written after the log read is in `live`, an earlier one in the log.
        let (mut live, _) = self.watch(target);
        let mut watch = crate::api::ReplyWatch::new(after_seq, input);
        let busy = || self.runtime_of(target).is_some_and(|rt| rt.busy);
        let waited = tokio::time::timeout(timeout, async {
            let mut check_log = true;
            let mut closed = false;
            loop {
                let quiet = closed || (!busy() && live.is_empty());
                if std::mem::take(&mut check_log) || quiet {
                    for line in self.log_after(target, watch.last_seq()).await? {
                        if let Some(end) = watch.feed(&line) {
                            return Ok(ReplyWaitState::End(end));
                        }
                    }
                    if !settle_only && watch.needs_human().is_some() {
                        return Ok(ReplyWaitState::NeedsHuman);
                    }
                    if closed {
                        return Ok(ReplyWaitState::Idle);
                    }
                    // Idle only from one snapshot of the thread taken after the read: no line
                    // landed since (else read it first), no run, and nothing queued, held (a
                    // queue held by Stop or a resend is not busy), steering or starting.
                    if quiet && !settle_only {
                        match self.inner.store.card_and_fold(target) {
                            Some((card, _)) if card.applied_seq > watch.last_seq() => {
                                check_log = true;
                                continue;
                            }
                            Some((_, fold)) if !fold_is_idle(&fold) || busy() => {}
                            _ => return Ok(ReplyWaitState::Idle),
                        }
                    }
                }
                match live.recv().await {
                    // A gap (a line published before this one was missed): read the log instead.
                    Ok(ThreadLive::Line(line)) if line.seq > watch.last_seq() + 1 => {
                        check_log = true
                    }
                    Ok(ThreadLive::Line(line)) => {
                        if let Some(end) = watch.feed(&line) {
                            return Ok(ReplyWaitState::End(end));
                        }
                        if !settle_only && watch.needs_human().is_some() {
                            return Ok(ReplyWaitState::NeedsHuman);
                        }
                    }
                    Ok(_) => {}
                    Err(RecvError::Lagged(_)) => check_log = true,
                    Err(RecvError::Closed) => closed = true,
                }
            }
        })
        .await;
        let state = match waited {
            Ok(Ok(state)) => state,
            Ok(Err(e)) => return Err(e),
            Err(_) => ReplyWaitState::TimedOut,
        };
        Ok(watch.result(target, state, return_reply))
    }

    /// A reply wait on a thread of this machine, for a local caller or a peer: checks the reply
    /// arguments, defaults `afterSeq` (with an input, the whole log, so the input's run is found even
    /// if it already ended; without one, the thread's current end) and bounds the wait.
    pub(crate) async fn reply_wait_on(
        &self,
        card: &ThreadCard,
        args: &ThreadWaitArgs,
    ) -> SurfaceResult {
        if args.run_id.is_some() || args.until_delegated_work_settled.is_some() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "afterSeq, inputId and returnReply cannot be combined with runId or untilDelegatedWorkSettled",
            );
        }
        if args
            .input_id
            .as_ref()
            .is_some_and(|id| id.as_str().trim().is_empty())
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "inputId must not be empty",
            );
        }
        let after_seq = args.after_seq.unwrap_or(if args.input_id.is_some() {
            0
        } else {
            card.applied_seq
        });
        let max = self.inner.opts.max_wait;
        let timeout = args
            .timeout_ms
            .map_or(max, |ms| Duration::from_millis(ms).min(max));
        match self
            .wait_reply(
                &card.id,
                after_seq,
                args.input_id.clone(),
                args.return_reply == Some(true),
                timeout,
            )
            .await
        {
            Ok(reply) => match serde_json::to_value(reply) {
                Ok(value) => SurfaceResult::ok(value),
                Err(e) => internal(e),
            },
            Err(e) => *e,
        }
    }

    /// `thread.wait` in reply mode: local, or on the peer that holds the thread.
    async fn thread_wait_reply(&self, caller: &Caller, args: ThreadWaitArgs) -> SurfaceResult {
        if let Some(denied) = history_denial(self, caller, &args.thread_id) {
            return denied.into();
        }
        let remote_host =
            match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
                Ok(h) => h,
                Err(e) => return e,
            };
        if let Some(peer_host) = remote_host {
            return crate::mcp::remote_dispatch::thread_wait_remote(self, caller, &peer_host, args)
                .await;
        }
        let card = match self.readable_local_thread(&args.thread_id) {
            Ok(c) if c.id != caller.thread_id => c,
            Ok(_) => {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "cannot wait on itself",
                );
            }
            Err(e) => return *e,
        };
        let is_child = card
            .parent
            .as_ref()
            .is_some_and(|parent| parent.thread_id == caller.thread_id);
        let covered = self.completion_wake_covered(&caller.thread_id, &card.id, None);
        let wait_mode_child =
            is_child || self.wait_mode_children(&caller.run_id).contains(&card.id);
        // Give up the run slot before the wait: the watched thread may need it to start.
        let (_guard, promotion) = self.register_inflight_wait(
            &caller.thread_id,
            &caller.run_id,
            super::wait_promotion::InflightWaitKind::Reply,
            wait_mode_child.then_some(&card.id),
        );
        let parked = self.park_caller(caller);
        let timeout = args.timeout_ms.map_or(self.inner.opts.max_wait, |ms| {
            Duration::from_millis(ms).min(self.inner.opts.max_wait)
        });
        let deadline = tokio::time::Instant::now() + timeout;
        let watch_host = self.clone();
        let watch_card = card.clone();
        let watch_args = args.clone();
        let mut wait =
            Box::pin(async move { watch_host.reply_wait_on(&watch_card, &watch_args).await });
        let mut promoted = None;
        let result = tokio::select! {
            biased;
            result = &mut wait => Some(result),
            signal = promotion => match signal {
                Ok(signal) => { promoted = Some(signal); None },
                Err(_) => Some((&mut wait).await),
            },
        };
        if promoted.is_some() && !covered {
            let host = self.clone();
            let caller_id = caller.thread_id.clone();
            let target_id = card.id.clone();
            self.spawn_background_wait(async move {
                if let SurfaceResult::Ok { value, .. } = wait.await {
                    let outcome = value.get("outcome").and_then(|v| v.as_str());
                    if matches!(outcome, Some("replied" | "needs_human"))
                        || (outcome == Some("failed")
                            && value.get("runOutcome").and_then(|v| v.as_str()) == Some("failed"))
                    {
                        host.wake_wait_completion(&caller_id, &target_id, value)
                            .await;
                    }
                }
            });
        }
        if let Some(parked) = parked {
            parked.resume().await;
        }
        if let Some(signal) = promoted {
            let mut value = json!({
                "released": "promoted_to_background",
                "backgroundReason": "queued_follow_up",
                "triggerInputId": signal.trigger_input_id,
                "threadId": card.id,
                "childStillRunning": self.runtime_of(&card.id).is_some_and(|rt| rt.busy),
                "next": "A new message from the person arrived, so this wait moved to the background while the child keeps running. Answer the person's new message now; the child's result will wake this thread when it finishes.",
            });
            value["wakesOnCompletion"] = json!(true);
            if !covered {
                value["wakesOnCompletion"] = json!(true);
                value["backgroundDeadlineMs"] = json!(
                    deadline
                        .saturating_duration_since(tokio::time::Instant::now())
                        .as_millis() as u64
                );
                value["next"] = json!(
                    "Answer the person's new message now; this thread will be woken with the result if it arrives within the original wait window."
                );
            } else {
                value["next"] = json!(
                    "Answer the person's new message now; its result will wake this thread when it finishes."
                );
            }
            return SurfaceResult::ok(value);
        }
        result.expect("promotion returned above")
    }

    /// The reply inbox's clock: milliseconds since this host started.
    fn inbox_now(&self) -> u64 {
        self.inner.reply_inbox_clock.elapsed().as_millis() as u64
    }

    /// S3: watches for the reply to an outside client's message (the run that consumes `input`,
    /// by [crate::api::ReplyWatch]'s rules) and files it in that client's inbox, keyed by the
    /// caller identity its token gives (`client:<tokenId>`). Waits through open requests, at most
    /// the inbox's time to live. A message already watched or delivered (a retried send) is left
    /// as it is and only reported. The watch never ends silently while the client could still read
    /// it: a deleted thread, or a log that stays unreadable after [INBOX_WATCH_ATTEMPTS] tries,
    /// files a `failed` delivery saying why.
    pub(crate) fn watch_for_inbox(
        &self,
        owner: &ThreadId,
        thread: &ThreadId,
        input: &goat2_contracts::InputId,
        after: u64,
    ) -> Result<crate::api::InboxWatch, crate::api::InboxFull> {
        use goat2_contracts::ThreadReplyOutcome;
        if self.is_shutting_down() {
            return Err(crate::api::InboxFull::Pending);
        }
        let owner = owner.as_str().to_owned();
        let state = self
            .inner
            .reply_inbox
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .watch(&owner, thread, input, self.inbox_now())?;
        if state != crate::api::InboxWatch::Started {
            return Ok(state);
        }
        let host = self.clone();
        let owner_for_task = owner.clone();
        let (thread_for_task, input_for_task) = (thread.clone(), input.clone());
        let task = tokio::spawn(async move {
            let ttl = Duration::from_millis(crate::api::REPLY_INBOX_TTL_MS);
            let started = tokio::time::Instant::now();
            let deleted = || {
                (
                    ThreadReplyOutcome::Failed,
                    None,
                    None,
                    "The thread was deleted before the run that took this message ended."
                        .to_owned(),
                )
            };
            let mut failures = 0u32;
            // (outcome, run, reply seq, summary text), or None when the inbox's hour passed.
            let filed = loop {
                if host.is_shutting_down() {
                    break None;
                }
                let left = ttl.saturating_sub(started.elapsed());
                if left.is_zero() {
                    break None;
                }
                match host
                    .wait_reply_until(
                        &thread_for_task,
                        after,
                        Some(input_for_task.clone()),
                        true,
                        left,
                        true,
                    )
                    .await
                {
                    Ok(reply) => match reply.outcome {
                        ThreadReplyOutcome::Replied | ThreadReplyOutcome::Failed => {
                            let text = reply.reply_text.or(reply.reason).unwrap_or_default();
                            break Some((reply.outcome, reply.run_id, reply.reply_seq, text));
                        }
                        // A settle-only wait is idle only when the thread's feed closed: deleted.
                        ThreadReplyOutcome::Idle => break Some(deleted()),
                        _ => break None,
                    },
                    Err(_) if host.inner.store.card(&thread_for_task).is_none() => {
                        break Some(deleted());
                    }
                    Err(e) => {
                        if host.is_shutting_down() {
                            break None;
                        }
                        failures += 1;
                        if failures >= INBOX_WATCH_ATTEMPTS {
                            let why = match *e {
                                SurfaceResult::Error { error } => error.message,
                                _ => "the thread log could not be read".to_owned(),
                            };
                            break Some((
                                ThreadReplyOutcome::Failed,
                                None,
                                None,
                                format!(
                                    "GOAT could not follow the thread to find this reply ({why}); read the thread with thread.read."
                                ),
                            ));
                        }
                        tokio::time::sleep(Duration::from_secs(1 << failures)).await;
                        if host.is_shutting_down() {
                            break None;
                        }
                    }
                }
            };
            let now = host.inbox_now();
            let mut inbox = host
                .inner
                .reply_inbox
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            match filed {
                Some((outcome, run_id, reply_seq, text)) => {
                    let summary: String = text
                        .chars()
                        .take(goat2_contracts::THREAD_REPLY_SUMMARY_MAX_CHARS)
                        .collect();
                    inbox.deliver(
                        &owner_for_task,
                        goat2_contracts::ThreadReplyDelivery {
                            delivery_id: String::new(),
                            thread_id: thread_for_task.clone(),
                            in_reply_to_input_id: input_for_task.clone(),
                            outcome,
                            run_id,
                            reply_seq,
                            summary,
                        },
                        now,
                    );
                }
                // The inbox's hour passed or host is shutting down: forget the pending watch.
                None => inbox.forget(&owner_for_task, &thread_for_task, &input_for_task),
            }
        });
        self.track(&task);
        if self.is_shutting_down() {
            task.abort();
            self.inner
                .reply_inbox
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .forget(&owner, thread, input);
            return Err(crate::api::InboxFull::Pending);
        }
        Ok(state)
    }

    /// Mirrors the final `RunFinished` answer for a local `thread.send { replyTo }` into the
    /// durable SQLite `external_mailboxes` store using a fixed-length deterministic SHA-256
    /// `clientRequestId` so retries never duplicate deliveries.
    pub(crate) fn watch_for_external_mailbox(
        &self,
        peer_id: String,
        thread: ThreadId,
        input: goat2_contracts::InputId,
        after: u64,
    ) {
        use goat2_contracts::ThreadReplyOutcome;
        if self.is_shutting_down() {
            return;
        }
        let watcher_guard = match self.inner.external_mailboxes.acquire_watcher(
            peer_id.clone(),
            "local",
            thread.as_str(),
            input.as_str(),
        ) {
            Ok(guard) => guard,
            Err(crate::core::external_mailbox::WatcherAcquireRejection::Duplicate) => return,
            Err(crate::core::external_mailbox::WatcherAcquireRejection::CapacityReached) => {
                tracing::warn!(
                    peer_id = %peer_id,
                    thread_id = thread.as_str(),
                    input_id = input.as_str(),
                    max = crate::core::external_mailbox::MAX_ACTIVE_MAILBOX_WATCHERS,
                    "external mailbox watcher cap reached; skipping local auto-mirror watch"
                );
                return;
            }
        };
        let host = self.clone();
        let task = tokio::spawn(async move {
            let _watcher_guard = watcher_guard;
            let ttl = Duration::from_millis(crate::api::REPLY_INBOX_TTL_MS);
            let started = tokio::time::Instant::now();
            let mut failures = 0u32;
            let filed = loop {
                if host.is_shutting_down() {
                    break None;
                }
                if !host
                    .inner
                    .external_mailboxes
                    .has_live_peer_async(
                        peer_id.clone(),
                        crate::core::external_mailbox::now_unix_ms(),
                    )
                    .await
                    .unwrap_or(false)
                {
                    break None;
                }
                let left = ttl.saturating_sub(started.elapsed());
                if left.is_zero() {
                    break None;
                }
                match host
                    .wait_reply_until(&thread, after, Some(input.clone()), true, left, true)
                    .await
                {
                    Ok(reply) => match reply.outcome {
                        ThreadReplyOutcome::Replied => {
                            let text = reply.reply_text.or(reply.reason).unwrap_or_default();
                            break Some((crate::api::MailboxMessageKind::Reply, text));
                        }
                        ThreadReplyOutcome::Failed => {
                            let text = reply
                                .reply_text
                                .or(reply.reason)
                                .unwrap_or_else(|| "Run failed.".to_owned());
                            break Some((crate::api::MailboxMessageKind::Error, text));
                        }
                        ThreadReplyOutcome::Idle => {
                            break Some((
                                crate::api::MailboxMessageKind::Error,
                                "The thread was deleted before the run that took this message ended."
                                    .to_owned(),
                            ));
                        }
                        _ => break None,
                    },
                    Err(_) if host.inner.store.card(&thread).is_none() => {
                        break Some((
                            crate::api::MailboxMessageKind::Error,
                            "The thread was deleted before the run that took this message ended."
                                .to_owned(),
                        ));
                    }
                    Err(_) => {
                        if host.is_shutting_down() {
                            break None;
                        }
                        failures += 1;
                        if failures >= INBOX_WATCH_ATTEMPTS {
                            break None;
                        }
                        tokio::time::sleep(Duration::from_secs(1 << failures)).await;
                        if host.is_shutting_down() {
                            break None;
                        }
                    }
                }
            };
            if let Some((kind, raw_text)) = filed {
                let text = crate::core::external_mailbox::truncate_utf8(
                    if raw_text.is_empty() {
                        "(empty reply)"
                    } else {
                        &raw_text
                    },
                    crate::core::external_mailbox::MAILBOX_MAX_MESSAGE_BYTES,
                );
                let dedup_key = crate::core::external_mailbox::auto_reply_dedup_key(
                    "local",
                    thread.as_str(),
                    input.as_str(),
                );
                match host
                    .inner
                    .external_mailboxes
                    .send_async(
                        peer_id.clone(),
                        thread.as_str().to_owned(),
                        "local".to_owned(),
                        kind,
                        text,
                        Some(input.as_str().to_owned()),
                        Some(dedup_key),
                        None,
                        crate::core::external_mailbox::now_unix_ms(),
                    )
                    .await
                {
                    Ok(_) | Err(crate::core::external_mailbox::MailboxError::NotFound(_)) => {}
                    Err(err) => {
                        tracing::warn!(
                            peer_id = %peer_id,
                            thread_id = thread.as_str(),
                            input_id = input.as_str(),
                            error = ?err,
                            "failed to auto-mirror local reply into external mailbox"
                        );
                    }
                }
            }
        });
        self.track(&task);
        if self.is_shutting_down() {
            task.abort();
        }
    }

    /// Mirrors a remote `thread.send { host, replyTo }` final answer into the origin host's
    /// durable SQLite `external_mailboxes` store (closes G4 even during mixed-version rollouts).
    pub(crate) fn watch_remote_for_external_mailbox(
        &self,
        caller: Caller,
        peer_host: String,
        peer_id: String,
        remote_thread: ThreadId,
        remote_input: goat2_contracts::InputId,
        after_seq: u64,
    ) {
        if self.is_shutting_down() {
            return;
        }
        let watcher_guard = match self.inner.external_mailboxes.acquire_watcher(
            peer_id.clone(),
            peer_host.clone(),
            remote_thread.as_str(),
            remote_input.as_str(),
        ) {
            Ok(guard) => guard,
            Err(crate::core::external_mailbox::WatcherAcquireRejection::Duplicate) => return,
            Err(crate::core::external_mailbox::WatcherAcquireRejection::CapacityReached) => {
                tracing::warn!(
                    peer_id = %peer_id,
                    peer_host = %peer_host,
                    thread_id = remote_thread.as_str(),
                    input_id = remote_input.as_str(),
                    max = crate::core::external_mailbox::MAX_ACTIVE_MAILBOX_WATCHERS,
                    "external mailbox watcher cap reached; skipping remote auto-mirror watch"
                );
                return;
            }
        };
        let host = self.clone();
        let outside_grant = crate::auth::active_outside_client();
        let task = tokio::spawn(crate::auth::ACTIVE_OUTSIDE_CLIENT.scope(
            outside_grant,
            async move {
                let _watcher_guard = watcher_guard;
                let cfg = RemoteMailboxWatchConfig {
                    max_total: Duration::from_secs(30 * 60),
                    needs_human_initial_backoff: REMOTE_MAILBOX_NEEDS_HUMAN_BACKOFF_INITIAL,
                    needs_human_max_backoff: REMOTE_MAILBOX_NEEDS_HUMAN_BACKOFF_MAX,
                };
                run_remote_external_mailbox_watch_loop(
                    &host,
                    RemoteMailboxWatchTarget {
                        peer_host: &peer_host,
                        peer_id: &peer_id,
                        remote_thread: &remote_thread,
                        remote_input: &remote_input,
                        after_seq,
                        cfg,
                    },
                    |cursor_seq| {
                        let host = host.clone();
                        let caller = caller.clone();
                        let peer_host = peer_host.clone();
                        let remote_thread = remote_thread.clone();
                        let remote_input = remote_input.clone();
                        async move {
                            let args = crate::api::ThreadWaitArgs {
                                thread_id: remote_thread,
                                host: Some(peer_host.clone()),
                                run_id: None,
                                timeout_ms: Some(25_000),
                                after_seq: Some(cursor_seq),
                                input_id: Some(remote_input),
                                return_reply: Some(true),
                                until_delegated_work_settled: None,
                            };
                            crate::mcp::remote_dispatch::thread_wait_remote(
                                &host, &caller, &peer_host, args,
                            )
                            .await
                        }
                    },
                )
                .await;
            },
        ));
        self.track(&task);
        if self.is_shutting_down() {
            task.abort();
        }
    }

    /// S3: the `inbox` field of an outside client's `thread.send` result: watches the message
    /// (once, also when a retried send finds it) from its `baselineSeq`.
    fn inbox_state(
        &self,
        caller: &Caller,
        thread: &ThreadId,
        input: &goat2_contracts::InputId,
        value: &serde_json::Value,
    ) -> &'static str {
        if self.is_shutting_down() {
            return "unavailable";
        }
        let Some(after) = value["baselineSeq"].as_u64() else {
            return "unavailable";
        };
        match self.watch_for_inbox(&caller.thread_id, thread, input, after) {
            Ok(crate::api::InboxWatch::Started | crate::api::InboxWatch::Watching) => "watching",
            Ok(crate::api::InboxWatch::Delivered) => "delivered",
            Err(_) => "full",
        }
    }

    /// `thread.send {waitForReply}`: the send's result plus `reply` for its own input, or
    /// `replyUnavailable` saying why there is none. The send stands whatever the wait does.
    async fn attach_reply(
        &self,
        caller: &Caller,
        host: Option<String>,
        timeout_ms: Option<u64>,
        mut sent: SurfaceResult,
    ) -> SurfaceResult {
        let SurfaceResult::Ok { value, .. } = &mut sent else {
            return sent;
        };
        let thread_id = value["threadId"].as_str().map(ThreadId::new);
        let input_id = value["inputId"].as_str().map(goat2_contracts::InputId::new);
        let baseline = value["baselineSeq"].as_u64();
        let (Some(thread_id), Some(input_id), Some(baseline)) = (thread_id, input_id, baseline)
        else {
            let why = match value["baselineUnavailable"].as_str() {
                Some(reason) => format!(
                    "The message was sent, but its log position could not be read ({reason}), so there is no reply wait: read the thread with thread.read."
                ),
                None => "The machine that took the message did not return baselineSeq (it runs an older GOAT 2), so there is no reply wait: read the thread with thread.read.".to_owned(),
            };
            value["reply"] = serde_json::Value::Null;
            value["replyUnavailable"] = json!(why);
            return sent;
        };
        let wait = ThreadWaitArgs {
            thread_id,
            timeout_ms,
            host,
            run_id: None,
            until_delegated_work_settled: None,
            after_seq: Some(baseline),
            input_id: Some(input_id),
            return_reply: Some(true),
        };
        match self.thread_wait_reply(caller, wait).await {
            SurfaceResult::Ok { value: reply, .. } => value["reply"] = reply,
            SurfaceResult::Error { error } => {
                value["reply"] = serde_json::Value::Null;
                value["replyUnavailable"] = json!(error.message);
            }
            SurfaceResult::NeedsHuman { .. } => {
                value["reply"] = serde_json::Value::Null;
                value["replyUnavailable"] =
                    json!("The reply wait needs a person first: read the thread with thread.read.");
            }
        }
        sent
    }

    fn mcp_fork_target(
        &self,
        caller: &Caller,
        id: Option<&ThreadId>,
    ) -> Result<(), Box<SurfaceError>> {
        if let Some(id) = id
            && id != &caller.thread_id
        {
            self.own_child(caller, id)
                .map_err(|r| Box::new(refusal(r)))?;
        }
        Ok(())
    }

    fn organize_target(
        &self,
        caller: &Caller,
        args: &goat2_contracts::ThreadOrganizeInput,
    ) -> Result<(ThreadId, bool), Box<SurfaceResult>> {
        use goat2_contracts::ThreadOrganizeInput as In;
        let target = match args {
            In::Pin { thread_id, .. }
            | In::Unpin { thread_id, .. }
            | In::Snooze { thread_id, .. }
            | In::Unsnooze { thread_id, .. }
            | In::Settle { thread_id, .. }
            | In::Unsettle { thread_id, .. }
            | In::Archive { thread_id, .. }
            | In::Unarchive { thread_id, .. }
            | In::MarkUnread { thread_id, .. } => thread_id.as_ref(),
        };
        if let Some(client) = outside_client_for_caller(caller) {
            let Some(id) = target else {
                return Err(Box::new(err(
                    ErrorCode::InvalidRequest,
                    "target_required",
                    "Pass threadId: this MCP client is not running inside a GOAT thread.",
                )));
            };
            let card = self.readable_local_thread(id)?;
            if client.runtime_mode_ceiling().is_none_or(|ceiling| {
                crate::bot::routing::exceeds(&ceiling, &card.engine.runtime_mode)
            }) {
                return Err(Box::new(SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "runtime_mode_escalation_denied",
                    format!(
                        "Thread {} runs in {} mode, above this client token's {} mode.",
                        card.id,
                        card.engine.runtime_mode.as_str(),
                        client.mode.as_str()
                    ),
                    false,
                )));
            }
            return Ok((card.id, false));
        }
        match target {
            None => Ok((caller.thread_id.clone(), true)),
            Some(id) if *id == caller.thread_id => Ok((id.clone(), true)),
            // Its children and the threads it launched here (thread.launch), as for
            // thread.interrupt: a coordinator archives the lanes it launched.
            Some(id) => self
                .own_child_or_launch(caller, id)
                .map(|card| (card.id, false)),
        }
    }

    /// The thread a local `thread.resend` answers and the runtime mode it runs under: for an
    /// outside MCP client its token's ceiling; for a thread, any other thread on this machine
    /// whose runtime mode is not above the caller's (the local `thread.send` rule,
    /// docs/lanes/MCP-T3.md section 1).
    fn resend_target(
        &self,
        caller: &Caller,
        target: &ThreadId,
    ) -> Result<(ThreadCard, goat2_contracts::RuntimeMode), Box<SurfaceResult>> {
        let card = self.readable_local_thread(target)?;
        let ceiling = if let Some(client) = outside_client_for_caller(caller) {
            client.runtime_mode_ceiling().ok_or_else(|| {
                Box::new(SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "capability_denied",
                    "This tool changes the environment, and this MCP client was approved for read-only access.",
                    false,
                ))
            })?
        } else {
            if card.id == caller.thread_id {
                return Err(Box::new(err(
                    ErrorCode::PermissionDenied,
                    "not_allowed",
                    "a thread cannot answer its own Retry or drop",
                )));
            }
            self.inner
                .store
                .card(&caller.thread_id)
                .map(|c| c.engine.runtime_mode)
                .ok_or_else(|| {
                    Box::new(err(
                        ErrorCode::NotFound,
                        "thread_not_found",
                        "caller thread not found",
                    ))
                })?
        };
        if crate::bot::routing::exceeds(&ceiling, &card.engine.runtime_mode) {
            return Err(Box::new(SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "runtime_mode_escalation_denied",
                format!(
                    "Thread {} runs in {} mode, above the caller's {} mode; nothing was changed.",
                    card.id,
                    card.engine.runtime_mode.as_str(),
                    ceiling.as_str()
                ),
                false,
            )));
        }
        Ok((card, ceiling))
    }

    /// Answers thread `id`'s pending "The engine could not start. Retry or drop?" with `choice`
    /// as `answered_by`, never when the thread runs above `ceiling` (checked in its actor). Only
    /// that hold: nothing reached the engine, so a resend is safe. A "Not sure a message reached
    /// the agent" hold stays with the person (a resend could do the work twice). Local and peer
    /// `thread.resend` both end here.
    pub(crate) async fn apply_thread_resend(
        &self,
        id: &ThreadId,
        choice: crate::api::ResendChoice,
        ceiling: goat2_contracts::RuntimeMode,
        answered_by: String,
    ) -> SurfaceResult {
        use goat2_contracts::{RequestKind, RequestOutcome};
        let Some(fold) = self.inner.store.fold(id) else {
            return err(ErrorCode::NotFound, "thread_not_found", "thread not found");
        };
        let resends: Vec<_> = fold
            .open_requests
            .iter()
            .filter(|r| r.kind == RequestKind::Resend)
            .collect();
        let Some(hold) = resends
            .iter()
            .find(|r| r.summary == super::actor::START_FAILED_SUMMARY)
        else {
            if !resends.is_empty() {
                return err(
                    ErrorCode::PermissionDenied,
                    "human_required",
                    format!(
                        "Thread {id} asks whether to resend a message that may already have reached its agent; only the person resends or drops that."
                    ),
                );
            }
            return err(
                ErrorCode::FailedPrecondition,
                "no_pending_resend",
                format!(
                    "Thread {id} has no pending \"The engine could not start. Retry or drop?\"; nothing was changed."
                ),
            );
        };
        let request_id = hold.request_id.clone();
        let run_id = hold.run_id.clone();
        let resolution = super::actor::Resolution {
            request_id: request_id.clone(),
            outcome: match choice {
                crate::api::ResendChoice::Resend => RequestOutcome::Resend,
                crate::api::ResendChoice::Drop => RequestOutcome::Dropped,
            },
            option_id: None,
            text: Some(clamp_chars(
                &format!("{} by {answered_by}", choice.as_str()),
                goat2_contracts::limits::REQUEST_CONTEXT_MAX_CHARS,
            )),
            answers: None,
            answered_by: Some(answered_by),
        };
        match ask(self, id, |tx| {
            Msg::ResolveWithCeiling(resolution, ceiling, tx)
        })
        .await
        {
            Ok(()) => SurfaceResult::ok(json!({
                "threadId": id,
                "choice": choice.as_str(),
                "requestId": request_id,
                "runId": run_id,
            })),
            Err(r) => {
                let e = crate::api::command_error(r.code, r.message);
                SurfaceResult::err(e.code, e.reason, e.message, e.retryable)
            }
        }
    }

    /// An archived thread asks nobody to resend any more: every open Retry or drop of thread `id`
    /// is dropped (its held messages are discarded), recorded as dropped by `by`, each only
    /// while the thread's runtime mode is within `ceiling` (checked in its actor, as the archive
    /// was): a raise between the archive and the drop leaves the hold for the person.
    pub(crate) async fn drop_resends_on_archive(
        &self,
        id: &ThreadId,
        by: &str,
        ceiling: goat2_contracts::RuntimeMode,
    ) {
        use goat2_contracts::{RequestKind, RequestOutcome};
        // The side chats the archive took along are archived too.
        let mut threads = vec![id.clone()];
        threads.extend(
            self.inner
                .store
                .cards()
                .into_iter()
                .filter(|side| side.side_chat_of.as_ref() == Some(id) && side.archived_at.is_some())
                .map(|side| side.id),
        );
        for thread in threads {
            let Some(fold) = self.inner.store.fold(&thread) else {
                continue;
            };
            for hold in fold
                .open_requests
                .into_iter()
                .filter(|r| r.kind == RequestKind::Resend)
            {
                let resolution = super::actor::Resolution {
                    request_id: hold.request_id,
                    outcome: RequestOutcome::Dropped,
                    option_id: None,
                    text: Some(clamp_chars(
                        &format!("dropped: the thread was archived by {by}"),
                        goat2_contracts::limits::REQUEST_CONTEXT_MAX_CHARS,
                    )),
                    answers: None,
                    answered_by: Some(by.to_owned()),
                };
                if let Err(refusal) = ask(self, &thread, |tx| {
                    Msg::ResolveWithCeiling(resolution, ceiling.clone(), tx)
                })
                .await
                {
                    tracing::warn!(thread = %thread, reason = %refusal.message, "an archived thread's Retry or drop stayed open");
                }
            }
        }
    }

    /// Who a thread's MCP call acts as, in the words the thread's log keeps.
    pub(crate) fn caller_label(&self, caller: &Caller) -> String {
        if outside_client_for_caller(caller).is_some() {
            return "an MCP client".to_owned();
        }
        self.inner
            .store
            .card(&caller.thread_id)
            .map(|c| format!("thread \"{}\" ({})", c.title, c.id))
            .unwrap_or_else(|| format!("thread {}", caller.thread_id))
    }

    /// Atomically applies an outside client's `pin` / `unpin` / `archive` / `unarchive` action
    /// under the target thread's card write lock (`append_decided`) so a concurrent runtime-mode
    /// raise can never race past the client's ceiling. A peer's `thread.organize` with `host`
    /// runs here too, under the caller's ceiling (remote_dispatch `handle_remote_organize`).
    pub(crate) fn apply_outside_client_organize(
        &self,
        id: &ThreadId,
        action: goat2_contracts::ThreadOrganizeInput,
        ceiling: &goat2_contracts::RuntimeMode,
    ) -> SurfaceResult {
        use goat2_contracts::ThreadOrganizeInput as In;
        let is_unarchive = matches!(action, In::Unarchive { .. });
        if is_unarchive
            && crate::bot::registry::bot_of_thread(self, id)
                .is_some_and(|b| b.archived_at.is_some())
        {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "restore the bot before unarchiving its session thread",
            );
        }
        // An archive or unarchive of a main thread also changes its side chats, which are threads
        // with their own runtime mode: each one the cascade would change must be within the ceiling
        // too, or nothing is changed. The cascade checks each again under its own card lock.
        if matches!(action, In::Archive { .. } | In::Unarchive { .. })
            && let Some(main) = self.inner.store.card(id)
            && main.side_chat_of.is_none()
        {
            let archiving = matches!(action, In::Archive { .. });
            if let Some(side) = self.inner.store.cards().into_iter().find(|side| {
                side.side_chat_of.as_ref() == Some(id)
                    && if archiving {
                        side.archived_at.is_none()
                    } else {
                        main.archived_at.is_some() && side.archived_at == main.archived_at
                    }
                    && crate::bot::routing::exceeds(ceiling, &side.engine.runtime_mode)
            }) {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "runtime_mode_escalation_denied",
                    format!(
                        "Side chat {} of thread {} runs in {} mode, above caller ceiling {}; nothing was changed.",
                        side.id,
                        id,
                        side.engine.runtime_mode.as_str(),
                        ceiling.as_str()
                    ),
                    false,
                );
            }
        }
        let mut refused: Option<SurfaceResult> = None;
        let mut noop = false;
        let mut archive_side_chats: Option<(bool, Option<String>)> = None;
        let written = self.append_decided(id, |card| {
            if crate::bot::routing::exceeds(ceiling, &card.engine.runtime_mode) {
                refused = Some(SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "runtime_mode_escalation_denied",
                    format!(
                        "Thread {} runs in {} mode, above caller ceiling {}.",
                        card.id,
                        card.engine.runtime_mode.as_str(),
                        ceiling.as_str()
                    ),
                    false,
                ));
                return Vec::new();
            }
            match &action {
                In::Pin { .. } => {
                    if card.archived_at.is_some() {
                        refused = Some(err(
                            ErrorCode::InvalidRequest,
                            "invalid_request",
                            format!("Thread {} is archived.", card.id),
                        ));
                        return Vec::new();
                    }
                    match crate::thread_actions::pin_change(
                        card,
                        None,
                        crate::thread_actions::now_ms(),
                    ) {
                        Some(change) => vec![LogEvent::ThreadChanged(Box::new(change))],
                        None => {
                            noop = true;
                            Vec::new()
                        }
                    }
                }
                In::Unpin { .. } => {
                    if card.pinned_at.is_none() && card.pin_order_key.is_none() {
                        noop = true;
                        return Vec::new();
                    }
                    vec![LogEvent::ThreadChanged(Box::new(
                        goat2_contracts::ThreadChanged {
                            pinned_at: Some(None),
                            pin_order_key: Some(None),
                            ..Default::default()
                        },
                    ))]
                }
                In::Archive { .. } | In::Unarchive { .. } => {
                    let archived = matches!(action, In::Archive { .. });
                    if card.archived_at.is_some() == archived {
                        noop = true;
                        return Vec::new();
                    }
                    let stamp = if archived {
                        if card.side_chat_of.is_some() {
                            Some(crate::util::now_rfc3339())
                        } else {
                            let at = chrono::Utc::now()
                                .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
                            archive_side_chats = Some((true, Some(at.clone())));
                            Some(at)
                        }
                    } else {
                        if card.side_chat_of.is_none() {
                            archive_side_chats = Some((false, card.archived_at.clone()));
                        }
                        None
                    };
                    vec![LogEvent::ThreadChanged(Box::new(
                        goat2_contracts::ThreadChanged {
                            archived_at: Some(stamp),
                            ..Default::default()
                        },
                    ))]
                }
                _ => unreachable!(
                    "only Pin/Unpin/Archive/Unarchive reach apply_outside_client_organize"
                ),
            }
        });
        if let Some(error) = refused {
            return error;
        }
        if let Err(error) = written {
            return internal(error);
        }
        // An archive closes the thread's terminals and releases its devices, as a person's archive
        // does (commands `archive_thread`); a cascade closes its side chats' too.
        let mut closed: Vec<ThreadId> = Vec::new();
        if !noop && matches!(action, In::Archive { .. }) {
            closed.push(id.clone());
        }
        if !noop && let Some((archived, stamp)) = archive_side_chats {
            let sides: Vec<ThreadCard> = self
                .inner
                .store
                .cards()
                .into_iter()
                .filter(|side| side.side_chat_of.as_ref() == Some(id))
                .collect();
            if archived {
                if let Some(at) = stamp {
                    for side in sides {
                        // A side chat raised above the ceiling since the check is left alone.
                        let appended = self.append_decided(&side.id, |card| {
                            if card.archived_at.is_some()
                                || crate::bot::routing::exceeds(ceiling, &card.engine.runtime_mode)
                            {
                                return Vec::new();
                            }
                            vec![LogEvent::ThreadChanged(Box::new(
                                goat2_contracts::ThreadChanged {
                                    archived_at: Some(Some(at.clone())),
                                    ..Default::default()
                                },
                            ))]
                        });
                        if matches!(appended, Ok(Some(_))) {
                            closed.push(side.id);
                        }
                    }
                }
            } else if let Some(at) = stamp {
                for side in sides {
                    let _ = self.append_decided(&side.id, |card| {
                        if card.archived_at.as_ref() != Some(&at)
                            || crate::bot::routing::exceeds(ceiling, &card.engine.runtime_mode)
                        {
                            return Vec::new();
                        }
                        vec![LogEvent::ThreadChanged(Box::new(
                            goat2_contracts::ThreadChanged {
                                archived_at: Some(None),
                                ..Default::default()
                            },
                        ))]
                    });
                }
            }
        }
        super::commands::spawn_release_thread_devices(self, closed.clone());
        super::commands::spawn_close_thread_terminals(self, closed);
        match self.inner.store.card(id) {
            Some(card) => SurfaceResult::ok(json!({ "sequence": card.applied_seq })),
            None => err(ErrorCode::NotFound, "thread_not_found", "thread not found"),
        }
    }

    /// The inventory context worktree.inventory and the cleanup preview read for this caller: only
    /// the project roots of the caller's own thread and its own direct children (none when neither
    /// has a project). An absolute `repo` must sit inside one of those roots or a worktree folder
    /// recorded on one of those projects' threads; anything else answers
    /// `permission_denied`/`not_your_project` before git runs. A relative `repo` is left to
    /// `scan`, which refuses it before git too.
    fn caller_inventory_context(
        &self,
        caller: &Caller,
        repo: Option<&std::path::Path>,
    ) -> Result<crate::worktree::inventory::InventoryContext, Box<SurfaceResult>> {
        use std::path::{Path, PathBuf};
        let mut ctx = crate::worktree::inventory::host_context(self)
            .map_err(|error| Box::new(inventory_error(error)))?;
        if outside_client_for_caller(caller).is_some() {
            return Ok(ctx);
        }
        let cards = self.inner.store.cards();
        let mut own: Vec<goat2_contracts::ProjectId> = Vec::new();
        for card in &cards {
            let mine = card.id == caller.thread_id
                || card.parent.as_ref().map(|p| &p.thread_id) == Some(&caller.thread_id);
            if let Some(project) = card.project_id.as_ref().filter(|_| mine)
                && !own.contains(project)
            {
                own.push(project.clone());
            }
        }
        let roots: Vec<PathBuf> = match &self.inner.projects {
            Ok(projects) => own
                .iter()
                .filter_map(|id| projects.get(id, false))
                .map(|p| PathBuf::from(p.workspace_root.as_str()))
                .collect(),
            Err(_) => Vec::new(),
        };
        if let Some(repo) = repo.filter(|r| r.is_absolute()) {
            // Resolve existing prefixes through symlinks and fold `.` / `..` even on a
            // nonexistent tail, so `own/../other/missing` or `own/link-to-other/missing`
            // never bypasses the ownership check before `scan` runs.
            let real = |p: &Path| {
                let mut out = PathBuf::new();
                for component in p.components() {
                    match component {
                        std::path::Component::Prefix(prefix) => out.push(prefix.as_os_str()),
                        std::path::Component::RootDir => out.push(component.as_os_str()),
                        std::path::Component::CurDir => {}
                        std::path::Component::ParentDir => {
                            out.pop();
                        }
                        std::path::Component::Normal(part) => {
                            out.push(part);
                            if let Ok(canon) = std::fs::canonicalize(&out) {
                                out = canon;
                            }
                        }
                    }
                }
                out
            };
            let target = real(repo);
            let worktrees = cards
                .iter()
                .filter(|c| c.project_id.as_ref().is_some_and(|p| own.contains(p)))
                .filter_map(|c| c.workspace.as_ref()?.worktree_path.clone())
                .filter(|p| !p.is_empty())
                .map(PathBuf::from);
            if !roots
                .iter()
                .cloned()
                .chain(worktrees)
                .any(|folder| target.starts_with(real(&folder)))
            {
                return Err(Box::new(err(
                    ErrorCode::PermissionDenied,
                    "not_your_project",
                    "a thread may only read worktrees of its own projects",
                )));
            }
        }
        let allowed_threads: std::collections::HashSet<&str> = cards
            .iter()
            .filter(|c| {
                c.id == caller.thread_id
                    || c.parent.as_ref().map(|p| &p.thread_id) == Some(&caller.thread_id)
                    || c.project_id.as_ref().is_some_and(|p| own.contains(p))
            })
            .map(|c| c.id.as_str())
            .collect();
        ctx.threads
            .retain(|t| allowed_threads.contains(t.thread_id.as_str()));
        ctx.project_roots = roots;
        Ok(ctx)
    }

    async fn workspace_root(
        &self,
        caller: &Caller,
        thread: Option<&ThreadId>,
        project: Option<&goat2_contracts::ProjectId>,
    ) -> Result<(String, Vec<std::path::PathBuf>), Box<SurfaceResult>> {
        if outside_client_for_caller(caller).is_some() {
            let mut known = resolved_thread_roots(
                self.inner
                    .store
                    .cards()
                    .into_iter()
                    .filter(|card| card.kind == ThreadKind::User || card.workspace.is_some())
                    .collect(),
            )
            .await;
            let root = if let Some(project) = project {
                let projects = self.inner.projects.as_ref().map_err(|_| {
                    Box::new(err(
                        ErrorCode::Unavailable,
                        "projects_unavailable",
                        "Projects service unavailable",
                    ))
                })?;
                let project = projects.get(project, false).ok_or_else(|| {
                    Box::new(err(ErrorCode::NotFound, "not_found", "Project not found"))
                })?;
                let root = project.workspace_root.as_str().to_owned();
                known.push(root.clone().into());
                root
            } else if let Some(tid) = thread {
                let card = self.readable_local_thread(tid)?;
                if card.workspace.is_some() || card.kind == ThreadKind::User {
                    card.resolved_cwd().to_owned()
                } else {
                    return Err(Box::new(err(
                        ErrorCode::FailedPrecondition,
                        "workspace_unavailable",
                        "Thread has no workspace",
                    )));
                }
            } else {
                return Err(Box::new(err(
                    ErrorCode::InvalidRequest,
                    "target_required",
                    "Pass projectId or threadId: this MCP client is not running inside a GOAT thread.",
                )));
            };
            return Ok(order_known_roots(root, known));
        }
        let caller_card = self.inner.store.card(&caller.thread_id).ok_or_else(|| {
            Box::new(err(
                ErrorCode::NotFound,
                "thread_not_found",
                "calling thread not found",
            ))
        })?;
        let card = match thread {
            Some(id) if id != &caller.thread_id => self.own_child(caller, id)?,
            _ => caller_card.clone(),
        };
        let mut known = resolved_thread_roots(
            self.inner
                .store
                .cards()
                .into_iter()
                .filter(|card| card.kind == ThreadKind::User || card.workspace.is_some())
                .collect(),
        )
        .await;
        let root = if let Some(project) = project {
            if caller_card.project_id.as_ref() != Some(project) {
                return Err(Box::new(err(
                    ErrorCode::PermissionDenied,
                    "not_your_project",
                    "a thread may only access its own project",
                )));
            }
            let projects = self.inner.projects.as_ref().map_err(|_| {
                Box::new(err(
                    ErrorCode::Unavailable,
                    "projects_unavailable",
                    "Projects service unavailable",
                ))
            })?;
            let project = projects.get(project, false).ok_or_else(|| {
                Box::new(err(ErrorCode::NotFound, "not_found", "Project not found"))
            })?;
            let root = project.workspace_root.as_str().to_owned();
            known.push(root.clone().into());
            root
        } else if card.workspace.is_some() || card.kind == ThreadKind::User {
            card.resolved_cwd().to_owned()
        } else {
            return Err(Box::new(err(
                ErrorCode::FailedPrecondition,
                "workspace_unavailable",
                "Thread has no workspace",
            )));
        };
        Ok(order_known_roots(root, known))
    }

    async fn workspace_write_root(
        &self,
        caller: &Caller,
        args: &WorkspaceWriteArgs,
    ) -> Result<(String, Vec<std::path::PathBuf>), Box<SurfaceResult>> {
        let root = self
            .workspace_root(caller, args.thread_id.as_ref(), args.project_id.as_ref())
            .await?;
        let card = self.inner.store.card(&caller.thread_id).ok_or_else(|| {
            Box::new(err(
                ErrorCode::NotFound,
                "thread_not_found",
                "calling thread not found",
            ))
        })?;
        if !matches!(
            card.engine.runtime_mode,
            goat2_contracts::RuntimeMode::AutoAcceptEdits
                | goat2_contracts::RuntimeMode::Auto
                | goat2_contracts::RuntimeMode::FullAccess
        ) {
            return Err(Box::new(err(
                ErrorCode::PermissionDenied,
                "edit_mode_required",
                "An edit-permitting runtime mode is required",
            )));
        }
        Ok(root)
    }

    async fn wait_child(
        &self,
        caller: &Caller,
        child: &ThreadId,
        timeout_ms: Option<u64>,
    ) -> SurfaceResult {
        let max = self.inner.opts.max_wait;
        let timeout = timeout_ms.map_or(max, |ms| Duration::from_millis(ms).min(max));
        let deadline = tokio::time::Instant::now() + timeout;
        let is_child = self
            .inner
            .store
            .card(child)
            .and_then(|card| card.parent)
            .is_some_and(|parent| parent.thread_id == caller.thread_id);
        let covered = self.completion_wake_covered(&caller.thread_id, child, None);
        // Register first, then check: a child finishing in between cannot be missed.
        let (_guard, promotion) = self.register_inflight_wait(
            &caller.thread_id,
            &caller.run_id,
            super::wait_promotion::InflightWaitKind::Child,
            Some(child),
        );
        let mut rx = self.add_waiter_with_detached(
            child,
            &caller.thread_id,
            caller.run_id.clone(),
            _guard.detached_flag(),
            !covered,
        );
        if !self.runtime_of(child).is_some_and(|rt| rt.busy) {
            drop(rx);
            self.prune_waiters(child);
            let card = self.inner.store.card(child);
            return SurfaceResult::ok(
                json!({ "released": "idle", "card": card.as_ref().map(card_json) }),
            );
        }
        let parked = self.park_caller(caller);
        let mut promotion_signal = None;
        let waited = tokio::select! {
            biased;
            signal = promotion => {
                match signal {
                    Ok(signal) => {
                        if covered {
                            // Reject a sender already removed from the waiter map before checking
                            // for a result it may have sent. A failed send preserves the wake.
                            rx.close();
                            match rx.try_recv() {
                                Ok(outcome) => Some(Ok(Ok(outcome))),
                                Err(_) => {
                                    #[cfg(test)]
                                    run_promotion_race_hook(child);
                                    drop(rx);
                                    self.prune_waiters(child);
                                    self.detach_wait_mode_child(&caller.thread_id, &caller.run_id, child);
                                    promotion_signal = Some(signal);
                                    None
                                }
                            }
                        } else {
                            match rx.try_recv() {
                                Ok(outcome) => Some(Ok(Ok(outcome))),
                                Err(_) => {
                                    let host = self.clone();
                                    let caller_id = caller.thread_id.clone();
                                    let target_id = child.clone();
                                    self.spawn_background_wait(async move {
                                        if let Ok(Ok(outcome)) = tokio::time::timeout_at(deadline, rx).await
                                            && matches!(outcome.status, goat2_contracts::ChildResultStatus::Completed | goat2_contracts::ChildResultStatus::Failed)
                                        {
                                            let result = json!({"released":"completed", "result":outcome_json(&outcome)});
                                            host.wake_wait_completion(&caller_id, &target_id, result).await;
                                        }
                                        host.prune_waiters(&target_id);
                                    });
                                    promotion_signal = Some(signal);
                                    None
                                }
                            }
                        }
                    }
                    Err(_) => Some(tokio::time::timeout(timeout, rx).await),
                }
            },
            outcome = tokio::time::timeout(timeout, &mut rx) => {
                drop(rx);
                if outcome.is_err() { self.prune_waiters(child); }
                Some(outcome)
            },
        };
        if let Some(parked) = parked {
            parked.resume().await;
        }
        if let Some(signal) = promotion_signal {
            let super::wait_promotion::PromotionReason::QueuedFollowUp = signal.reason;
            let mut value = json!({
                "released": "promoted_to_background",
                "backgroundReason": "queued_follow_up",
                "triggerInputId": signal.trigger_input_id,
                "childThreadId": child,
                "childStillRunning": self.runtime_of(child).is_some_and(|rt| rt.busy),
                "next": "A new message from the person arrived, so this wait moved to the background while the child keeps running. Answer the person's new message now; the child's result will wake this thread when it finishes.",
            });
            value["wakesOnCompletion"] = json!(true);
            if !is_child {
                value
                    .as_object_mut()
                    .expect("promotion object")
                    .remove("childThreadId");
                value["threadId"] = json!(child);
            }
            if !covered {
                value["backgroundDeadlineMs"] = json!(
                    deadline
                        .saturating_duration_since(tokio::time::Instant::now())
                        .as_millis() as u64
                );
                value["next"] = json!(
                    "Answer the person's new message now; this thread will be woken with the result if it arrives within the original wait window."
                );
            } else {
                value["next"] = json!(
                    "Answer the person's new message now; its result will wake this thread when it finishes."
                );
            }
            return SurfaceResult::ok(value);
        }
        let waited = waited.expect("promotion returned above");
        if waited.is_err() {
            self.prune_waiters(child);
        }
        match waited {
            Ok(Ok(outcome)) => SurfaceResult::ok(
                json!({ "released": "completed", "result": outcome_json(&outcome) }),
            ),
            Ok(Err(_)) => {
                SurfaceResult::ok(json!({ "released": "cancelled", "childThreadId": child }))
            }
            Err(_) => SurfaceResult::ok(json!({
                "released": "timeout",
                "waitTimedOut": true,
                "childThreadId": child,
                "next": "Do not poll: the child's result wakes this thread when it finishes.",
            })),
        }
    }

    async fn wait_started_child(
        &self,
        caller: &Caller,
        child: &ThreadId,
        timeout: Duration,
        mut rx: tokio::sync::oneshot::Receiver<ChildOutcome>,
        promotion: tokio::sync::oneshot::Receiver<super::wait_promotion::PromotionSignal>,
    ) -> SurfaceResult {
        let parked = self.park_caller(caller);
        let mut promoted = None;
        let waited = tokio::select! {
            biased;
            signal = promotion => match signal {
                Ok(signal) => {
                    rx.close();
                    match rx.try_recv() {
                        Ok(outcome) => Some(Ok(Ok(outcome))),
                        Err(_) => {
                            #[cfg(test)]
                            run_promotion_race_hook(child);
                            drop(rx);
                            self.prune_waiters(child);
                            self.detach_wait_mode_child(&caller.thread_id, &caller.run_id, child);
                            promoted = Some(signal);
                            None
                        }
                    }
                }
                Err(_) => Some(tokio::time::timeout(timeout, rx).await),
            },
            result = tokio::time::timeout(timeout, &mut rx) => {
                drop(rx);
                if result.is_err() { self.prune_waiters(child); }
                Some(result)
            },
        };
        if let Some(parked) = parked {
            parked.resume().await;
        }
        if let Some(signal) = promoted {
            return SurfaceResult::ok(json!({
                "released": "promoted_to_background", "backgroundReason": "queued_follow_up",
                "triggerInputId": signal.trigger_input_id, "childThreadId": child,
                "childStillRunning": self.runtime_of(child).is_some_and(|rt| rt.busy),
                "wakesOnCompletion": true,
                "next": "Answer the person's new message now; its result will wake this thread when it finishes.",
            }));
        }
        match waited.expect("promotion returned above") {
            Ok(Ok(outcome)) => {
                SurfaceResult::ok(json!({"released":"completed", "result":outcome_json(&outcome)}))
            }
            Ok(Err(_)) => SurfaceResult::ok(json!({"released":"cancelled"})),
            Err(_) => {
                self.prune_waiters(child);
                SurfaceResult::ok(json!({"released":"timeout", "waitTimedOut":true}))
            }
        }
    }

    async fn continue_child_round(
        &self,
        caller: &Caller,
        args: ThreadStartMcpInput,
        continue_from: goat2_contracts::ProjectText,
    ) -> SurfaceResult {
        use goat2_contracts::{ThreadEnvMode, ThreadStartMcpIsolation, ThreadStartMcpRole};
        if args.capabilities.is_some() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "continueFrom cannot change capabilities",
            );
        }
        if args.interaction_mode.is_some() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "continueFrom cannot change interactionMode",
            );
        }
        if args.role != Some(ThreadStartMcpRole::Review) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "continueFrom requires role='review'",
            );
        }
        if args.task.trim_start().starts_with('/') {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "continueFrom does not accept slash-command prompts",
            );
        }
        let target_id = ThreadId::new(continue_from.as_str());
        let child = match self.own_child(caller, &target_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        if self.is_thread_in_plan_mode(&caller.thread_id) && !self.is_thread_in_plan_mode(&child.id)
        {
            return crate::core::interaction_mode_escalation_denied_error("continueFrom");
        }
        if child.archived_at.is_some() {
            return err(
                ErrorCode::FailedPrecondition,
                "thread_archived",
                "cannot continue an archived child thread",
            );
        }
        if self.with_fence(child.clone()).fenced.is_some() {
            return err(
                ErrorCode::FailedPrecondition,
                "thread_fenced",
                "cannot continue a fenced child thread",
            );
        }
        if args
            .machine
            .as_ref()
            .and_then(|m| crate::mcp::remote_dispatch::resolve_target_machine(self, m))
            .is_some()
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "continueFrom cannot target a remote machine",
            );
        }
        if args.model.is_some() || args.target.is_some() {
            let resolved = match child_selection(self, &child, &args) {
                Ok(sel) => sel,
                Err(e) => return *e,
            };
            if resolved.instance_id != child.engine.model_selection.instance_id {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "continueFrom cannot change the child's provider",
                );
            }
            if resolved.model != child.engine.model_selection.model {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "continueFrom cannot change the child's model",
                );
            }
        }
        let child_isolation = if child
            .workspace
            .as_ref()
            .is_some_and(|w| w.mode == ThreadEnvMode::Worktree)
        {
            ThreadStartMcpIsolation::Worktree
        } else {
            ThreadStartMcpIsolation::Shared
        };
        if let Some(isolation) = args.isolation
            && isolation != child_isolation
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "continueFrom cannot change the child's isolation",
            );
        }
        if let Some(mode) = &args.runtime_mode
            && mode != &child.engine.runtime_mode
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "continueFrom cannot change the child's runtimeMode",
            );
        }
        let fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let review_round = json!({
            "continuedFrom": continue_from.as_str(),
            "conversation": "continued",
        });
        let continue_key = args
            .client_request_id
            .as_deref()
            .map(|k| format!("mcp:{}:continue:{}:{k}", caller.thread_id, child.id));
        let by_item_id = ItemId::new(format!(
            "mcp:{}:thread.continue:{}:{}",
            caller.run_id,
            child.id,
            args.client_request_id
                .clone()
                .unwrap_or_else(|| new_id("call"))
        ));
        if let Some(key) = &continue_key {
            let found = match self.input_with_key(&child.id, key).await {
                Ok(found) => found,
                Err(e) => return *e,
            };
            if found.is_some() {
                let started = started_json(&child, None);
                if args.mode != Some(StartMode::Wait) {
                    return SurfaceResult::ok(json!({
                        "started": started,
                        "reviewRound": review_round,
                        "deduplicated": true,
                        "completedSteps": [],
                    }));
                }
                self.record_wait_mode(&caller.run_id, &child.id);
                drop(fenced);
                let waited = self
                    .wait_child(caller, &child.id, args.timeout_ms.map(|ms| ms.min(60_000)))
                    .await;
                return match waited {
                    SurfaceResult::Ok { value, meta, .. } => SurfaceResult::Ok {
                        value: json!({
                            "started": started,
                            "reviewRound": review_round,
                            "deduplicated": true,
                            "completedSteps": [],
                            "wait": value,
                        }),
                        meta,
                        images: Vec::new(),
                    },
                    other => other,
                };
            }
        }
        if self.runtime_of(&child.id).is_some_and(|rt| rt.busy) {
            return err(
                ErrorCode::Conflict,
                "thread_busy",
                "cannot continue a child thread that is still running",
            );
        }
        let Some(reservation) = self.reserve_child(&caller.thread_id) else {
            return SurfaceResult::err(
                ErrorCode::ResourceExhausted,
                "child_budget",
                self.child_budget_message(),
                true,
            );
        };
        // Record the new review round on the parent log before starting the child input so the
        // parent timeline reflects every round (v1 delegated_task.review-continue).
        let already_recorded = if args.client_request_id.is_some() {
            match self.whole_log(&caller.thread_id).await {
                Ok(lines) => lines.iter().any(
                    |l| matches!(&l.event, LogEvent::ChildStarted(c) if c.by_item_id == by_item_id),
                ),
                Err(e) => return *e,
            }
        } else {
            false
        };
        let _registration = self
            .inner
            .child_registrations
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let child_fold = self.inner.store.fold(&child.id);
        let accepted_inputs_before = child_fold.as_ref().map(|fold| fold.counters.inputs);
        if child_fold.is_some_and(|fold| fold.report.is_some())
            && let Err(e) = self.append(
                &child.id,
                vec![LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        report: Some(None),
                        ..Default::default()
                    },
                ))],
            )
        {
            return internal(e);
        }
        let registration_known = self
            .inner
            .store
            .fold(&caller.thread_id)
            .is_some_and(|fold| {
                fold.running_child_registrations.iter().any(|registration| {
                    registration.child_thread_id == child.id
                        && registration.accepted_inputs_before == accepted_inputs_before
                })
            });
        let mut events = Vec::new();
        if !registration_known {
            events.push(LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    child_registration: Some(goat2_contracts::ChildRegistration {
                        child_thread_id: child.id.clone(),
                        accepted_inputs_before,
                    }),
                    ..Default::default()
                },
            )));
        }
        if !already_recorded {
            events.push(LogEvent::ChildStarted(ChildStarted {
                child_thread_id: child.id.clone(),
                task: args.task.clone(),
                by_item_id,
            }));
        }
        if !events.is_empty()
            && let Err(e) = self.append(&caller.thread_id, events)
        {
            return internal(e);
        }
        drop(_registration);
        if self
            .inner
            .scheduled_tasks
            .is_scheduled_task_origin(self, &caller.thread_id, &caller.run_id)
            .await
            .unwrap_or(false)
        {
            self.inner
                .scheduled_tasks
                .mark_scheduled_descendant(child.id.clone());
        }
        let wait = args.mode == Some(StartMode::Wait);
        let rx = wait.then(|| {
            self.record_wait_mode(&caller.run_id, &child.id);
            let (guard, promotion) = self.register_inflight_wait(
                &caller.thread_id,
                &caller.run_id,
                super::wait_promotion::InflightWaitKind::StartWait,
                Some(&child.id),
            );
            (
                self.add_waiter_with_detached(
                    &child.id,
                    &caller.thread_id,
                    caller.run_id.clone(),
                    guard.detached_flag(),
                    false,
                ),
                guard,
                promotion,
            )
        });
        let input = NewInput {
            context_records: Vec::new(),
            caller_run: None,
            from: InputSource::System,
            created_by: Some(goat2_contracts::Actor::Agent),
            sender_thread_id: Some(caller.thread_id.clone()),
            creation_source: Some(goat2_contracts::CreationSource::Mcp),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            text: args.task,
            attachments: Vec::new(),
            mode: None,
            client_request_id: continue_key.unwrap_or_else(|| {
                format!(
                    "mcp:{}:continue:{}:{}",
                    caller.thread_id,
                    child.id,
                    new_id("call")
                )
            }),
            model_override: None,
        };
        if crate::bot::registry::bot_of_thread(self, &child.id)
            .is_some_and(|b| b.archived_at.is_some())
        {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "this bot is archived; restore it before sending messages",
            );
        }
        if let Err(r) = ask(self, &child.id, |tx| Msg::Input(input, tx)).await {
            return internal(r.message);
        }
        drop(reservation);
        drop(fenced);
        let started = started_json(
            &child,
            Some(if wait {
                StartMode::Wait
            } else {
                StartMode::Async
            }),
        );
        let Some((rx, _guard, promotion)) = rx else {
            return SurfaceResult::ok(json!({
                "started": started,
                "reviewRound": review_round,
                "next": "The child's result wakes this thread when it finishes; do not poll.",
            }));
        };
        let max = self.inner.opts.max_wait;
        let timeout = args
            .timeout_ms
            .map_or(max, |ms| Duration::from_millis(ms.min(60_000)).min(max));
        let mut result = self
            .wait_started_child(caller, &child.id, timeout, rx, promotion)
            .await;
        if let SurfaceResult::Ok { value, .. } = &mut result {
            value["started"] = started;
            value["reviewRound"] = review_round;
        }
        result
    }
}

/// The MCP answer for a path the agent check refused: a missing entry is not_found; a path that
/// escapes the workspace, enters Git metadata or cannot be resolved safely is refused.
fn agent_path_refusal(e: crate::mcp::workspace_path::AgentPathError) -> SurfaceResult {
    match e {
        crate::mcp::workspace_path::AgentPathError::Io(io)
            if io.kind() == std::io::ErrorKind::NotFound =>
        {
            err(ErrorCode::NotFound, "not_found", "Path not found")
        }
        _ => err(
            ErrorCode::PermissionDenied,
            "invalid_workspace_path",
            "The workspace path could not be read safely",
        ),
    }
}

/// The host data folder guard for agent workspace calls; an unresolvable data folder refuses.
fn private_data(
    data_dir: &std::path::Path,
) -> Result<crate::mcp::workspace_path::PrivateData, Box<SurfaceResult>> {
    crate::mcp::workspace_path::PrivateData::new(data_dir).map_err(|_| {
        Box::new(err(
            ErrorCode::Internal,
            "operation_failed",
            "The host data folder could not be resolved",
        ))
    })
}

fn private_data_refusal() -> SurfaceResult {
    err(
        ErrorCode::PermissionDenied,
        "workspace_path_outside_root",
        "Private host data",
    )
}

impl Host {
    async fn screen_run_owned(
        &self,
        caller: &Caller,
        args: goat2_contracts::ScreenRunRequest,
        screen_capable: bool,
    ) -> SurfaceResult {
        let guard = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(error) => return *error,
        };
        // The Pool's main bot: the cell runs under the absolute end of the brain permit its fence
        // confirmed, so no input of it is sent after another machine may hold the brain, however
        // long the cell waits to start (GOAT2_POOL=1).
        let brain_deadline = if caller.kind == ThreadKind::Bot {
            match crate::bot::pool_brain::output_permit(self, &caller.thread_id) {
                Ok(permit) => permit.map(|p| (p.until, p.until_wall_ms)),
                Err(why) => {
                    return err(
                        ErrorCode::FailedPrecondition,
                        "brain_fenced",
                        why.to_string(),
                    );
                }
            }
        } else {
            None
        };
        if !screen_capable {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "screen_engine_not_ready",
                "This engine cannot run screen cells yet.",
                false,
            );
        }
        // Invocation tokens require the separate binding/validation implementation. Never
        // treat a syntactically valid but unvalidated token as authority for a cell.
        if args.invocation_token.is_some() {
            return err(
                ErrorCode::FailedPrecondition,
                "screen_invocation_token_unvalidated",
                "Screen invocation tokens cannot be validated by this host yet.",
            );
        }
        let Some(runtime) = self.runtime_of(&caller.thread_id) else {
            return err(
                ErrorCode::FailedPrecondition,
                "no_active_run",
                "The run has ended.",
            );
        };
        if runtime.stopping {
            return err(
                ErrorCode::FailedPrecondition,
                "screen_stopped",
                "The run is stopping.",
            );
        }
        // Some engines allow MCP calls before start_turn answers. The run id is a stable,
        // host-issued fallback until the native turn id becomes available; it is never supplied
        // by the caller and does not grant authority.
        let turn_id = runtime
            .screen_turn_id
            .clone()
            .unwrap_or_else(|| caller.run_id.to_string());
        let ticket = match self.inner.screen.admit(caller.thread_id.as_str()) {
            Ok(ticket) => ticket,
            Err(error) => {
                return err(
                    ErrorCode::FailedPrecondition,
                    "screen_pending_limit",
                    error.to_string(),
                );
            }
        };
        // Run termination marks stopping before signalling cancellation. If that signal
        // preceded admission, do not start a ticket that missed it while holding the fence.
        if self
            .runtime_of(&caller.thread_id)
            .is_some_and(|rt| rt.stopping)
        {
            return err(
                ErrorCode::FailedPrecondition,
                "screen_stopped",
                "The run is stopping.",
            );
        }
        let landed_calls = ticket.landed_calls();
        let held_images = ticket.images();
        let cell_actions = ticket.actions();
        let cell_id = new_id("cell");
        let safe_title = args.title.as_deref().and_then(|raw| {
            let scrubbed = McpHost::redact_text(self, raw);
            if scrubbed != raw {
                return None;
            }
            goat2_contracts::validate_safe_cell_title_str(Some(raw))
        });
        let started = std::time::Instant::now();
        let started_at = crate::util::now_rfc3339();
        let wall = args
            .limits
            .as_ref()
            .and_then(|l| l.cell_wall_ms)
            .unwrap_or(goat2_contracts::SCREEN_CELL_WALL_MS);
        let limits =
            serde_json::to_value(args.limits.unwrap_or_default()).expect("screen limits serialize");
        crate::bot::capabilities::install_vault_policy(self);
        if let Some(secrets) = self.secret_requests() {
            self.inner.screen.set_secret_requests(secrets.clone());
        }
        let upload_card = self
            .inner
            .store
            .card(&caller.thread_id)
            .filter(|card| card.workspace.is_some() || card.kind == ThreadKind::User);
        let upload_roots: Vec<std::path::PathBuf> = match upload_card {
            Some(card) => crate::worktree::wiring::resolve_thread_cwd(&card)
                .await
                .ok()
                .filter(|p| !p.trim().is_empty())
                .map(std::path::PathBuf::from)
                .into_iter()
                .collect(),
            None => Vec::new(),
        };
        let outcome = self
            .inner
            .screen
            .run(
                ticket,
                crate::screen::child::CellRequest {
                    run_id: caller.run_id.as_str(),
                    turn_id: &turn_id,
                    cell_id: &cell_id,
                    code: &args.code,
                    reset: args.reset.unwrap_or(false),
                    limits,
                    wall_ms: u64::from(wall),
                    mode: crate::screen::goat_port::CellMode::Screen,
                    code_ctx: None,
                    binding_hints: &runtime.screen_binding_hints,
                    upload_roots: &upload_roots,
                    brain_deadline,
                },
            )
            .await;
        let (frame, waited, reset) = match outcome {
            Ok(result) => (result.frame, result.waited, result.context_reset),
            Err(error) => {
                let (status, code, message) = if !landed_calls.lock().unwrap().is_empty() {
                    (
                        "failed",
                        "unknown_outcome",
                        "The screen call may have landed; inspect the target before retrying.",
                    )
                } else {
                    match error {
                        crate::screen::supervisor::SupervisorError::Stopped => {
                            ("stopped", "stopped", "Screen cell stopped.")
                        }
                        crate::screen::supervisor::SupervisorError::Child(
                            crate::screen::child::ChildError::Deadline,
                        ) => ("deadline", "deadline", "Screen cell deadline exceeded."),
                        crate::screen::supervisor::SupervisorError::PendingLimit => (
                            "failed",
                            "pending_limit",
                            "A screen cell is already pending.",
                        ),
                        _ => (
                            "failed",
                            "runtime_unavailable",
                            "The screen cell runtime is unavailable.",
                        ),
                    }
                };
                (
                    json!({"status": status, "error": {"code":code, "message":message}, "console": []}),
                    false,
                    false,
                )
            }
        };
        let status = match frame["status"].as_str() {
            Some("completed") => goat2_contracts::ScreenRunStatus::Completed,
            Some("stopped") => goat2_contracts::ScreenRunStatus::Stopped,
            Some("deadline") => goat2_contracts::ScreenRunStatus::Deadline,
            Some("resource_exhausted" | "output_limit") => {
                goat2_contracts::ScreenRunStatus::ResourceExhausted
            }
            _ => goat2_contracts::ScreenRunStatus::Failed,
        };
        let possibly_landed: Vec<_> = landed_calls.lock().unwrap().iter().copied().collect();
        // Screenshots reach the model only when the cell returned their imageRef (v1 attached
        // reply.image to the result the same way); the rest are dropped here and never stored.
        let images = attached_images(
            status.clone(),
            frame.get("value"),
            std::mem::take(&mut *held_images.lock().unwrap()),
        );
        let thumbnails =
            keep_screen_thumbnails(&self.inner.assets, &caller.thread_id, &cell_id, &images);
        let completed_at = crate::util::now_rfc3339();
        let (action_kind, action_count, steps, raw_targets, calls) = {
            let actions = cell_actions.lock().unwrap();
            let kind = match actions.kind() {
                goat2_contracts::ScreenCellActionKind::Observe if !possibly_landed.is_empty() => {
                    goat2_contracts::ScreenCellActionKind::Input
                }
                kind => kind,
            };
            (
                kind,
                actions.action_count,
                actions.steps.clone(),
                actions.targets.clone(),
                actions.calls.clone(),
            )
        };
        let duration_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        let error_code = if status != goat2_contracts::ScreenRunStatus::Completed {
            let code = match status {
                goat2_contracts::ScreenRunStatus::Stopped => "stopped",
                goat2_contracts::ScreenRunStatus::Deadline => "deadline",
                goat2_contracts::ScreenRunStatus::ResourceExhausted => "resource_exhausted",
                _ => frame["error"]["code"]
                    .as_str()
                    .unwrap_or("downstream_failure"),
            };
            Some(code.to_owned())
        } else {
            None
        };
        let status_str = match status {
            goat2_contracts::ScreenRunStatus::Completed => "completed",
            goat2_contracts::ScreenRunStatus::Stopped => "stopped",
            goat2_contracts::ScreenRunStatus::Deadline => "deadline",
            goat2_contracts::ScreenRunStatus::ResourceExhausted => "resource_exhausted",
            goat2_contracts::ScreenRunStatus::Failed
            | goat2_contracts::ScreenRunStatus::Unknown(_) => "failed",
        };
        let action_str = match action_kind {
            goat2_contracts::ScreenCellActionKind::Observe => "observe",
            goat2_contracts::ScreenCellActionKind::Open => "open",
            goat2_contracts::ScreenCellActionKind::Launch => "launch",
            goat2_contracts::ScreenCellActionKind::Input => "input",
            goat2_contracts::ScreenCellActionKind::Mixed
            | goat2_contracts::ScreenCellActionKind::Unknown(_) => "mixed",
        };
        let scrubbed_targets: Vec<goat2_contracts::ScreenTargetLabel> = raw_targets
            .into_iter()
            .filter(|t| {
                McpHost::redact_text(self, &t.label) == t.label
                    && t.bundle_id
                        .as_deref()
                        .is_none_or(|b| McpHost::redact_text(self, b) == b)
                    && t.tab_id
                        .as_deref()
                        .is_none_or(|id| McpHost::redact_text(self, id) == id)
            })
            .collect();
        let calls: Vec<_> = calls
            .into_iter()
            .map(|mut call| {
                if call.subject.as_ref().is_some_and(|subject| {
                    McpHost::redact_text(self, &subject.label) != subject.label
                }) {
                    call.subject = None;
                }
                if call
                    .error_code
                    .as_ref()
                    .is_some_and(|code| McpHost::redact_text(self, code) != *code)
                {
                    call.error_code = None;
                }
                call
            })
            .collect();
        let screen_run_meta =
            goat2_contracts::sanitize_screen_run_meta(&goat2_contracts::ScreenRunMeta {
                cell_id: Some(cell_id.clone()),
                title: safe_title,
                status: Some(status_str.to_owned()),
                action: Some(action_str.to_owned()),
                action_count: (action_count > 0).then(|| serde_json::Number::from(action_count)),
                duration_ms: Some(serde_json::Number::from(duration_ms)),
                steps: (!steps.is_empty()).then_some(steps),
                calls: (!calls.is_empty()).then_some(calls),
                targets: (!scrubbed_targets.is_empty()).then_some(scrubbed_targets),
                error_code: error_code.clone(),
                extra: std::collections::BTreeMap::new(),
            });
        if let Some(ref meta) = screen_run_meta {
            self.inner.cell_recovery.record_completed_screen(
                &caller.thread_id,
                &caller.run_id,
                meta.clone(),
            );
        }
        let item = goat2_contracts::TurnItem {
            id: ItemId::from(cell_id.as_str()),
            thread_id: caller.thread_id.clone(),
            run_id: Some(caller.run_id.clone()),
            provider_thread_id: None,
            provider_turn_id: runtime.screen_turn_id,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 0,
            status: goat2_contracts::TurnItemStatus::Completed,
            title: None,
            started_at: Some(started_at),
            completed_at: Some(completed_at.clone()),
            updated_at: completed_at,
            body: goat2_contracts::TurnItemBody::ScreenCell {
                cell_status: status.clone(),
                // From the calls the cell made (v1 ScreenCellRow verbs): an effect the label
                // cannot name still never reads as observe-only.
                action: action_kind,
                engine: None,
                duration_ms,
                images: thumbnails,
            },
        };
        // Run end cannot pass this fence until the cell's row is persisted.
        let _guard = guard;
        if let Err(error) = self.append(
            &caller.thread_id,
            vec![LogEvent::ItemCompleted(Box::new(
                goat2_contracts::ItemCompleted {
                    run_id: caller.run_id.clone(),
                    item,
                    engine_locator: None,
                    blob: None,
                },
            ))],
        ) {
            return internal(error);
        }
        let mut truncated = Vec::new();
        if frame["valueTruncated"] == true {
            truncated.push("value");
        }
        if frame["consoleTruncated"] == true {
            truncated.push("console");
        }
        if reset {
            truncated.push("context_reset");
        }
        // Tabs are ready when a desktop adapter is attached to the relay OR the headless
        // `@goat2/browser-helper` fallback is ready (S2-16).
        let tab_availability = self.inner.tab_port.availability_json();
        let mut availability = vec![tab_availability];
        if self.inner.opts.app_engine.is_some() {
            let app_diag = self.screen_app_diagnostic(&caller.thread_id).await;
            let mut app_availability = json!({"kind": "app", "available": app_diag.available});
            if !app_diag.available {
                let reason = match app_diag.reason {
                    crate::screen::app_port::AppAvailabilityReason::PausedByHumanInput
                    | crate::screen::app_port::AppAvailabilityReason::EmergencyStopped => "paused",
                    crate::screen::app_port::AppAvailabilityReason::HelperUnreachable
                    | crate::screen::app_port::AppAvailabilityReason::PermissionMissing
                    | crate::screen::app_port::AppAvailabilityReason::IdentityUnverified
                    | crate::screen::app_port::AppAvailabilityReason::DriverUnavailable
                    | crate::screen::app_port::AppAvailabilityReason::DriverStopUnconfirmed => {
                        "helper_unavailable"
                    }
                    crate::screen::app_port::AppAvailabilityReason::DisabledInSettings => "no_host",
                    crate::screen::app_port::AppAvailabilityReason::Ready => "helper_unavailable",
                };
                app_availability["reason"] = json!(reason);
            }
            availability.push(app_availability);
        }
        if let Some(phone_engine) = self.inner.opts.phone_engine.as_ref() {
            let phone_availability = match phone_engine.readiness(&caller.thread_id).await {
                crate::screen::phone_port::PhoneReadiness::Ready => {
                    json!({"kind": "phone", "available": true})
                }
                crate::screen::phone_port::PhoneReadiness::NotReady { code, .. } => {
                    json!({"kind": "phone", "available": false, "reason": code})
                }
            };
            availability.push(phone_availability);
        }
        let mut value = json!({"runId":caller.run_id, "turnId":turn_id, "cellId":cell_id,
            "status":status, "console":frame["console"], "availability":availability, "possiblyLandedCallIds":possibly_landed});
        if let Some(result) = frame.get("value") {
            value["value"] = result.clone();
        }
        if !truncated.is_empty() {
            value["truncated"] = json!(truncated);
        }
        if let Some(partial) = frame
            .get("partial")
            .filter(|v| v.as_array().is_some_and(|a| !a.is_empty()))
        {
            value["partial"] = partial.clone();
        }
        if let Some(journal) = frame
            .get("journal")
            .filter(|v| v.as_array().is_some_and(|a| !a.is_empty()))
        {
            value["journal"] = journal.clone();
        }
        if frame.get("journalTruncated") == Some(&serde_json::Value::Bool(true)) {
            value["journalTruncated"] = json!(true);
        }
        let host_errors_may_have_landed =
            frame.get("hostErrorsMayHaveLanded") == Some(&serde_json::Value::Bool(true));
        let error_possible_commit = frame
            .get("error")
            .and_then(|e| e.get("safety"))
            .and_then(|s| s.get("possibleCommit"))
            == Some(&serde_json::Value::Bool(true));
        let possible_commit =
            !possibly_landed.is_empty() || host_errors_may_have_landed || error_possible_commit;
        if let Some(safety) = frame.get("safety").filter(|s| s.is_object()) {
            let mut safety_obj = safety.clone();
            if possible_commit {
                safety_obj["possibleCommit"] = json!(true);
            }
            value["safety"] = safety_obj;
        } else if possible_commit {
            value["safety"] = json!({"possibleCommit": true});
        }
        if let Some(opened) = frame.get("windowsOpened").filter(|v| v.is_array()) {
            value["windowsOpened"] = opened.clone();
        }
        if frame.get("windowsOpenedTruncated") == Some(&serde_json::Value::Bool(true)) {
            value["windowsOpenedTruncated"] = json!(true);
        }
        if frame.get("windowsOpenedUnverified") == Some(&serde_json::Value::Bool(true)) {
            value["windowsOpenedUnverified"] = json!(true);
        }
        if !images.is_empty() {
            let meta: Vec<serde_json::Value> = images
                .iter()
                .map(|img| {
                    let mut entry = json!({
                        "imageRef": img.image_ref,
                        "mimeType": img.mime_type,
                        "byteLen": img.bytes.len(),
                    });
                    if let Some((w, h)) = image_size(img.mime_type, &img.bytes) {
                        entry["width"] = json!(w.get());
                        entry["height"] = json!(h.get());
                    }
                    entry
                })
                .collect();
            value["imageMetadata"] = json!(meta);
        }
        if let Some(host_errors) = frame
            .get("hostErrors")
            .filter(|v| v.as_array().is_some_and(|a| !a.is_empty()))
        {
            value["hostErrors"] = host_errors.clone();
        }
        if frame.get("hostErrorsTruncated") == Some(&serde_json::Value::Bool(true)) {
            value["hostErrorsTruncated"] = json!(true);
        }
        if host_errors_may_have_landed {
            value["hostErrorsMayHaveLanded"] = json!(true);
        }
        if let Some(unawaited) = frame
            .get("unawaitedCallIds")
            .filter(|v| v.as_array().is_some_and(|a| !a.is_empty()))
        {
            value["unawaitedCallIds"] = unawaited.clone();
        }
        if frame.get("poisoned") == Some(&serde_json::Value::Bool(true)) {
            value["poisoned"] = json!(true);
        }
        if let Some(ref code) = error_code {
            let mut err_obj = frame
                .get("error")
                .and_then(serde_json::Value::as_object)
                .cloned()
                .unwrap_or_default();
            let effect_started = err_obj
                .get("effectStarted")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false)
                || !possibly_landed.is_empty()
                || host_errors_may_have_landed;
            const GENERIC_NEXT_STEP: &str = "Inspect the cell and retry if appropriate.";
            let existing_next = err_obj
                .get("nextStep")
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned);
            let next_step = if (!possibly_landed.is_empty() || host_errors_may_have_landed)
                && (existing_next.is_none() || existing_next.as_deref() == Some(GENERIC_NEXT_STEP))
            {
                "An earlier call may have landed; observe the target before retrying.".to_owned()
            } else {
                existing_next.unwrap_or_else(|| GENERIC_NEXT_STEP.to_owned())
            };
            err_obj.insert("code".into(), json!(code));
            if !err_obj.contains_key("message") && !frame["error"]["message"].is_null() {
                err_obj.insert("message".into(), frame["error"]["message"].clone());
            }
            err_obj.insert("effectStarted".into(), json!(effect_started));
            err_obj.insert("nextStep".into(), json!(next_step));
            err_obj.insert("cellId".into(), json!(cell_id));
            if !possibly_landed.is_empty() || host_errors_may_have_landed {
                err_obj.insert("nothingSent".into(), json!(false));
                let mut safety = err_obj
                    .get("safety")
                    .and_then(serde_json::Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                safety.insert("possibleCommit".into(), json!(true));
                err_obj.insert("safety".into(), serde_json::Value::Object(safety));
            }
            value["error"] = serde_json::Value::Object(err_obj);
        }
        if let Some(ref meta) = screen_run_meta {
            value["screenRun"] = json!(meta);
        }
        // G36 (owner order; envelope agreed with P3-U): an app call refused because computer-use
        // permission waits for the person answers needs_human with the engine's needs-you request,
        // so the agent ends its turn instead of retrying. Only for a cell that did not complete and
        // where no call may have landed: needs_human carries no cell result, so a cell with a
        // possible effect, or one that caught the refusal and finished, keeps its result and names
        // the request there.
        if cell_actions.lock().unwrap().permission_pending {
            // The attempt the engine has open now (a re-ask in the same run opens <base>_<n>,
            // G36 review P2), else the run's base id.
            let request = self
                .inner
                .store
                .fold(&caller.thread_id)
                .and_then(|fold| {
                    crate::cua::desk::open_permission_request(
                        fold.open_requests.iter().map(|r| &r.request_id),
                        &caller.thread_id,
                        &caller.run_id,
                    )
                })
                .unwrap_or_else(|| {
                    crate::cua::desk::permission_request_id(&caller.thread_id, &caller.run_id)
                });
            if possibly_landed.is_empty() && status != goat2_contracts::ScreenRunStatus::Completed {
                return SurfaceResult::NeedsHuman {
                    handoff: crate::api::Handoff {
                        handoff_id: request.to_string(),
                        approval: None,
                        kind: "approval".to_owned(),
                        title: PERMISSION_PENDING_TITLE.to_owned(),
                        state: "pending".to_owned(),
                        expires_at: None,
                        target_path: "screen.run".to_owned(),
                    },
                    // v1's request tool: call again after the approval (ComputerUseRequests.ts:453-458).
                    next: Some(crate::api::NextCall {
                        after: "approval".to_owned(),
                        path: "screen.run".to_owned(),
                        args: None,
                    }),
                    cell_abort: None,
                };
            }
            value["permissionRequestId"] = json!(request.to_string());
        }
        SurfaceResult::Ok {
            value,
            meta: waited.then(|| json!({"waitedReason":"Waiting for screen cell capacity."})),
            images,
        }
    }
}

/// The needs_human title for G36: the engine's static message and next step, kept for engines
/// that ignore the status.
const PERMISSION_PENDING_TITLE: &str = "Computer use is waiting for the person to allow it in System Settings. GOAT asked the person to allow computer use; end your turn and call again after they do.";

/// Keeps up to [goat2_contracts::SCREEN_CELL_MAX_IMAGES] of the screenshots a completed cell
/// returned as the row's thumbnails (decision 2026-11-30: the ScreenCell row holds image refs only;
/// the bytes go to the thread's asset store, never the log). Only images the engine already
/// redacted at capture reach here (AppImage obligations: P3-V masking, none while secure input is
/// focused), and only those the cell returned, so nothing is kept that the model did not see. An
/// image whose size cannot be read, or that the store refuses, is left out; the cell's result is
/// unaffected.
fn keep_screen_thumbnails(
    assets: &crate::assets::AssetService,
    thread_id: &ThreadId,
    cell_id: &str,
    images: &[crate::screen::app_port::AppImage],
) -> Vec<goat2_contracts::ScreenCellImageRef> {
    let mut kept = Vec::new();
    for (index, image) in images.iter().enumerate() {
        if kept.len() == goat2_contracts::SCREEN_CELL_MAX_IMAGES {
            break;
        }
        let mime_type = match image.mime_type {
            "image/png" => goat2_contracts::ScreenCellImageMime::Png,
            "image/jpeg" => goat2_contracts::ScreenCellImageMime::Jpeg,
            _ => continue,
        };
        let Some((width, height)) = image_size(image.mime_type, &image.bytes) else {
            continue;
        };
        let attachment_id = format!("{cell_id}.{index}");
        if !goat2_contracts::is_valid_screen_cell_attachment_id(&attachment_id) {
            continue;
        }
        if assets
            .put_thread_blob(thread_id, &attachment_id, image.mime_type, &image.bytes)
            .is_err()
        {
            continue;
        }
        kept.push(goat2_contracts::ScreenCellImageRef {
            attachment_id,
            mime_type,
            width,
            height,
            byte_len: image.bytes.len() as u64,
        });
    }
    kept
}

/// Pixel size from a PNG IHDR or a JPEG start-of-frame header; None when neither reads.
fn image_size(mime: &str, bytes: &[u8]) -> Option<(std::num::NonZeroU32, std::num::NonZeroU32)> {
    let be16 = |at: usize| -> Option<u32> {
        Some(u32::from(u16::from_be_bytes(
            bytes.get(at..at + 2)?.try_into().ok()?,
        )))
    };
    let (width, height) = match mime {
        "image/png" => {
            if bytes.get(..8)? != [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]
                || bytes.get(12..16)? != b"IHDR"
            {
                return None;
            }
            let be32 = |at: usize| -> Option<u32> {
                Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
            };
            (be32(16)?, be32(20)?)
        }
        "image/jpeg" => {
            if bytes.get(..2)? != [0xFF, 0xD8] {
                return None;
            }
            let mut at = 2;
            loop {
                if *bytes.get(at)? != 0xFF {
                    return None;
                }
                let marker = *bytes.get(at + 1)?;
                if marker == 0xFF {
                    at += 1;
                    continue;
                }
                if matches!(marker, 0xD8 | 0x01 | 0xD0..=0xD7) {
                    at += 2;
                    continue;
                }
                let length = be16(at + 2)? as usize;
                // Start of frame: every SOFn except DHT (C4), JPG (C8) and DAC (CC).
                if matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
                    break (be16(at + 7)?, be16(at + 5)?);
                }
                if marker == 0xDA || length < 2 {
                    return None;
                }
                at += 2 + length;
            }
        }
        _ => return None,
    };
    Some((
        std::num::NonZeroU32::new(width)?,
        std::num::NonZeroU32::new(height)?,
    ))
}

/// The screenshots a finished cell's live result carries: only for a completed cell, and only
/// those whose imageRef appears in the value it returned. A failed, stopped or timed-out cell
/// carries none, even if its frame holds a value; everything not attached is dropped here.
fn attached_images(
    status: goat2_contracts::ScreenRunStatus,
    returned: Option<&serde_json::Value>,
    held: Vec<crate::screen::app_port::AppImage>,
) -> Vec<crate::screen::app_port::AppImage> {
    if status != goat2_contracts::ScreenRunStatus::Completed {
        return Vec::new();
    }
    let mut refs = std::collections::BTreeSet::new();
    collect_strings(returned.unwrap_or(&serde_json::Value::Null), &mut refs);
    held.into_iter()
        .filter(|image| refs.contains(image.image_ref.as_str()))
        .collect()
}

/// Every string anywhere in a JSON value (keys excluded).
fn collect_strings<'a>(
    value: &'a serde_json::Value,
    out: &mut std::collections::BTreeSet<&'a str>,
) {
    match value {
        serde_json::Value::String(text) => {
            out.insert(text);
        }
        serde_json::Value::Array(items) => items.iter().for_each(|item| collect_strings(item, out)),
        serde_json::Value::Object(map) => map.values().for_each(|item| collect_strings(item, out)),
        _ => {}
    }
}

fn provider_redact(text: &str, secrets: &[String]) -> String {
    let mut result = text.to_owned();
    // Longer values first prevent a shorter value from exposing a suffix of another secret.
    for secret in secrets {
        result = result.replace(secret, crate::secrets::redact::replacement());
    }
    crate::secrets::redact::redact_text(&result)
}

fn redact_provider_value(value: &mut serde_json::Value, secrets: &[String]) {
    match value {
        serde_json::Value::String(text) => *text = provider_redact(text, secrets),
        serde_json::Value::Array(values) => values
            .iter_mut()
            .for_each(|v| redact_provider_value(v, secrets)),
        serde_json::Value::Object(values) => values
            .values_mut()
            .for_each(|v| redact_provider_value(v, secrets)),
        _ => {}
    }
}

impl Host {
    /// List implementation for a peer whose identity and scope were already checked.
    pub(crate) async fn thread_list_peer_authorized(
        &self,
        caller: &Caller,
        args: ThreadListArgs,
    ) -> SurfaceResult {
        if args.all_hosts == Some(true) {
            return crate::mcp::remote_dispatch::thread_list_everywhere(self, caller, args).await;
        }
        let remote_host =
            match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
                Ok(h) => h,
                Err(e) => return e,
            };
        if let Some(peer_host) = remote_host {
            return crate::mcp::remote_dispatch::thread_list_remote(self, caller, &peer_host, args)
                .await;
        }
        if args.project_id.is_some() && args.all_projects == Some(true) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "Cannot pass both projectId and allProjects: true",
            );
        }
        let detail = args.detail.unwrap_or_default();
        let include_finished = args.include_finished.unwrap_or(true);
        let limit = args
            .limit
            .unwrap_or(THREAD_LIST_DEFAULT_LIMIT)
            .clamp(1, THREAD_LIST_MAX_LIMIT) as usize;
        let after = match args.cursor.as_deref() {
            Some(raw) => match serde_json::from_str::<ThreadListCursor>(raw) {
                Ok(cursor) if !cursor.id.is_empty() => Some(cursor),
                _ => {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "Invalid cursor",
                    );
                }
            },
            None => None,
        };

        let title_needle = args.title_contains.as_deref().map(str::to_lowercase);
        let status_filters: Option<Vec<String>> = {
            let mut norm = Vec::new();
            if let Some(single) = args.status.as_deref() {
                let s = single.trim().to_ascii_lowercase();
                if !s.is_empty() {
                    norm.push(s);
                }
            }
            if let Some(list) = args.statuses.as_ref() {
                for raw in list {
                    let s = raw.trim().to_ascii_lowercase();
                    if !s.is_empty() && !norm.contains(&s) {
                        norm.push(s);
                    }
                }
            }
            (!norm.is_empty()).then_some(norm)
        };
        let has_workspace_filters = args.title_contains.is_some()
            || status_filters.is_some()
            || args.settled.is_some()
            || args.snoozed.is_some()
            || args.include_subagents.is_some();

        let caller_card = self.inner.store.card(&caller.thread_id);
        let caller_project = caller_card.as_ref().and_then(|c| c.project_id.clone());
        let is_bot_caller = caller.kind == ThreadKind::Bot
            || caller_card
                .as_ref()
                .is_some_and(|c| c.kind == ThreadKind::Bot);
        let is_unbound_caller = caller_project.is_none();

        // Scope resolution:
        // - Explicit `allProjects: true` => "all_projects"
        // - Explicit `projectId` => "project"
        // - Explicit `allProjects: false` => "project" (if bound) else "launched_by_self"
        // - Implicit (neither `projectId` nor `allProjects` passed):
        //   - Bot or unbound/scratch threads default to "all_projects"
        //   - Repo-bound non-bot threads keep "project" when workspace filters are present,
        //     otherwise "launched_by_self" (preserving existing repo-bound parent defaults).
        let (scope, target_project, include_own_children_in_all) =
            if args.all_projects == Some(true) {
                ("all_projects", None, false)
            } else if args.project_id.is_some() {
                ("project", args.project_id.as_ref(), false)
            } else if args.all_projects == Some(false) {
                if caller_project.is_some() {
                    ("project", caller_project.as_ref(), false)
                } else {
                    ("launched_by_self", None, true)
                }
            } else if is_bot_caller || is_unbound_caller {
                ("all_projects", None, !has_workspace_filters)
            } else if has_workspace_filters {
                ("project", caller_project.as_ref(), false)
            } else {
                ("launched_by_self", None, true)
            };

        let all_cards = self.inner.store.cards();
        let running = all_cards
            .iter()
            .filter(|c| {
                self.is_owned_child_or_launch(&caller.thread_id, c)
                    && self.runtime_of(&c.id).is_some_and(|rt| rt.busy)
            })
            .count();

        let matches_content = |c: &ThreadCard| -> bool {
            let title_ok = title_needle
                .as_deref()
                .is_none_or(|needle| c.title.to_lowercase().contains(needle));
            if !title_ok {
                return false;
            }
            if args
                .settled
                .is_some_and(|want| c.settled_at.is_some() != want)
            {
                return false;
            }
            if args
                .snoozed
                .is_some_and(|want| c.snoozed_until.is_some() != want)
            {
                return false;
            }
            let busy = self.runtime_of(&c.id).is_some_and(|rt| rt.busy);
            if !include_finished && !busy {
                return false;
            }
            status_filters
                .as_deref()
                .is_none_or(|wanted| card_matches_statuses(c, busy, wanted))
        };

        let visible_in_all_projects = |c: &ThreadCard| -> bool {
            match args.include_subagents {
                Some(true) => true,
                Some(false) => c.kind != ThreadKind::Worker,
                None => {
                    c.kind != ThreadKind::Worker
                        || (include_own_children_in_all
                            && self.is_owned_child_or_launch(&caller.thread_id, c))
                }
            }
        };

        let total_all_projects = all_cards
            .iter()
            .filter(|c| visible_in_all_projects(c) && matches_content(c))
            .count();

        let matching: Vec<ThreadCard> = match scope {
            "all_projects" => all_cards
                .into_iter()
                .filter(|c| visible_in_all_projects(c) && matches_content(c))
                .collect(),
            "project" => all_cards
                .into_iter()
                .filter(|c| {
                    target_project.is_none_or(|pid| c.project_id.as_ref() == Some(pid))
                        && visible_in_all_projects(c)
                        && matches_content(c)
                })
                .collect(),
            _ => all_cards
                .into_iter()
                .filter(|c| {
                    self.is_owned_child_or_launch(&caller.thread_id, c) && matches_content(c)
                })
                .collect(),
        };

        let total = matching.len();
        let hint: Option<String> = if scope != "all_projects" && total_all_projects > total {
            let unit = |n: usize| if n == 1 { "thread" } else { "threads" };
            let message = match scope {
                "project" => {
                    if let Some(pid) = args.project_id.as_ref() {
                        format!(
                            "Showing project '{pid}' only ({total} {}). Pass allProjects: true to list all {total_all_projects} {} across projects.",
                            unit(total),
                            unit(total_all_projects),
                        )
                    } else {
                        format!(
                            "Showing current project only ({total} {}). Pass allProjects: true to list all {total_all_projects} {} across projects.",
                            unit(total),
                            unit(total_all_projects),
                        )
                    }
                }
                _ => format!(
                    "Showing threads launched by this thread only ({total} {}). Pass allProjects: true to list all {total_all_projects} {} across projects.",
                    unit(total),
                    unit(total_all_projects),
                ),
            };
            Some(message)
        } else {
            None
        };

        let remaining = sort_and_filter_thread_cards(matching, after.as_ref());
        let remaining_after_cursor = remaining.len();
        let candidates: Vec<ThreadCard> = remaining.into_iter().take(limit).collect();
        let candidate_count = candidates.len();

        let build_payload = |packed: &[(ThreadCard, serde_json::Value, bool)]| {
            let returned = packed.len();
            let has_more = returned < remaining_after_cursor;
            let truncated_by_budget = returned < candidate_count;
            let next_cursor = has_more
                .then(|| {
                    packed.last().map(|(card, _, _)| {
                        serde_json::to_string(&ThreadListCursor {
                            updated_at: card.updated_at.clone(),
                            id: card.id.as_str().to_owned(),
                        })
                        .expect("thread list cursor serialization")
                    })
                })
                .flatten();
            let threads: Vec<serde_json::Value> =
                packed.iter().map(|(_, item, _)| item.clone()).collect();
            let children: Vec<serde_json::Value> = packed
                .iter()
                .filter(|(_, _, owned)| *owned)
                .map(|(_, item, _)| item.clone())
                .collect();
            let mut value = json!({
                "scope": scope,
                "detail": detail.as_str(),
                "children": children,
                "threads": threads,
                "running": running,
                "returned": returned,
                "total": total,
                "totalAllProjects": total_all_projects,
                "hasMore": has_more,
                "truncated": has_more,
                "truncatedByBudget": truncated_by_budget,
                "nextCursor": next_cursor,
            });
            if let Some(ref h) = hint {
                value["hint"] = json!(h);
            }
            value
        };

        let mut packed: Vec<(ThreadCard, serde_json::Value, bool)> =
            Vec::with_capacity(candidate_count);
        // Reserve empty-envelope bytes plus cursor/counter headroom for O(N) packing.
        let mut used_bytes = build_payload(&[]).to_string().len() + 192;
        let mut children_count = 0usize;
        for card in candidates {
            let busy = self.runtime_of(&card.id).is_some_and(|rt| rt.busy);
            let owned = self.is_owned_child_or_launch(&caller.thread_id, &card);
            let fenced_card = self.with_fence(card);
            let item = match detail {
                ListDetail::Summary => thread_summary_json(&fenced_card, busy),
                ListDetail::Full => thread_full_json(&fenced_card, busy),
            };
            let item_bytes = item.to_string().len();
            let mut added = item_bytes + usize::from(!packed.is_empty());
            if owned {
                added += item_bytes + usize::from(children_count > 0);
            }
            if !packed.is_empty() && used_bytes + added > MCP_LIST_PAGE_MAX_BYTES {
                break;
            }
            used_bytes += added;
            if owned {
                children_count += 1;
            }
            packed.push((fenced_card, item, owned));
        }

        let mut payload = build_payload(&packed);
        while packed.len() > 1 && payload.to_string().len() > MCP_LIST_PAGE_MAX_BYTES {
            packed.pop();
            payload = build_payload(&packed);
        }
        SurfaceResult::ok(payload)
    }
}

#[async_trait]
impl McpHost for Host {
    fn bot_proposals_enabled(&self) -> bool {
        self.options().bot_proposals_enabled
    }
    fn artifacts_enabled(&self) -> bool {
        self.artifact_store().is_some()
    }
    async fn provider_list(
        &self,
        caller: &Caller,
        args: crate::api::ProviderListArgs,
    ) -> SurfaceResult {
        use goat2_contracts::{
            ProviderOptionDescriptor, ServerProviderAuthStatus, ServerProviderState,
        };

        let search = match args.search.as_deref() {
            Some(value) if value.trim().is_empty() || value.trim().encode_utf16().count() > 200 => {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "search must contain 1 to 200 characters",
                );
            }
            Some(value) => value.trim().to_lowercase(),
            None => String::new(),
        };
        let remote_target =
            match crate::control::remote_settings::resolve_target(self, args.host.as_deref()) {
                Ok(target) => target,
                Err(res) => return res,
            };
        let Some(card) = self.inner.store.card(&caller.thread_id) else {
            return err(
                ErrorCode::NotFound,
                "thread_not_found",
                "calling thread not found",
            );
        };
        let (providers, remote_machine) = if let Some(remote) = remote_target {
            match crate::control::remote_settings::fetch_remote_providers(self, &remote).await {
                Ok((list, machine)) => (list, Some(machine)),
                Err(res) => return res,
            }
        } else {
            let Some(providers) = self
                .providers_ready(crate::providers::FIRST_LIST_WAIT)
                .await
            else {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "providers_unavailable",
                    "Provider checks are still running; call again in a minute",
                    true,
                );
            };
            (providers, None)
        };
        // Stored provider secrets. Values of at least MIN_SECRET_CHARS are redacted as
        // substrings everywhere in the answer. Shorter ones (saved before saves refused them)
        // would corrupt normal text as needles, so they are masked per field instead: a model,
        // option, choice or inherited value whose whole id, label or value EQUALS one is left
        // out (exact equality, never substrings), so a short secret is never echoed verbatim.
        let (mut secrets, short): (Vec<_>, Vec<_>) = self
            .inner
            .providers
            .redaction_values()
            .into_iter()
            .partition(|value| value.chars().count() >= crate::providers::MIN_SECRET_CHARS);
        secrets.sort_unstable_by_key(|value| std::cmp::Reverse(value.len()));
        let safe = |value: &str| {
            !short.iter().any(|s| s == value) && provider_redact(value, &secrets) == value
        };
        let inherited = &card.engine.model_selection;
        let descriptors = providers
            .iter()
            .find(|p| p.instance_id == inherited.instance_id)
            .and_then(|p| p.probe.models.iter().find(|m| m.slug == inherited.model))
            .and_then(|m| m.capabilities.as_ref())
            .and_then(|c| c.option_descriptors.as_ref());
        let inherited_options: Vec<_> = inherited
            .options
            .as_deref()
            .unwrap_or_default()
            .iter()
            .filter(|selection| {
                if !safe(&selection.id) || matches!(&selection.value, goat2_contracts::ProviderOptionSelectionValue::Text(value) if !safe(value)) { return false; }
                descriptors.is_some_and(|descriptors| {
                    descriptors.iter().any(|descriptor| match descriptor {
                        ProviderOptionDescriptor::Select { id, .. }
                        | ProviderOptionDescriptor::Boolean { id, .. } => id == &selection.id,
                    })
                })
            })
            .collect();
        let terms: Vec<_> = search.split_whitespace().collect();
        let rows: Vec<_> = providers.iter().filter(|provider| safe(provider.instance_id.as_str()) && safe(&provider.driver)).map(|provider| {
            let display_name = provider
                .display_name
                .as_deref()
                .filter(|name| !short.iter().any(|s| s == *name))
                .map(|name| provider_redact(name, &secrets));
            let provider_text = format!("{} {} {}", provider.instance_id, provider.driver, display_name.as_deref().unwrap_or("")).to_lowercase();
            let provider_words: Vec<_> = provider_text.split(|c: char| !c.is_alphanumeric()).chain(provider_text.split_whitespace()).collect();
            let model_safe = |model: &goat2_contracts::ServerProviderModel| {
                safe(&model.slug) && !short.iter().any(|s| s == &model.name)
            };
            let model_text = |model: &goat2_contracts::ServerProviderModel| {
                let name = provider_redact(&model.name, &secrets);
                let sub = model
                    .sub_provider
                    .as_deref()
                    .filter(|sp| !short.iter().any(|s| s == *sp))
                    .map(|sp| provider_redact(sp, &secrets))
                    .unwrap_or_default();
                format!("{} {} {}", model.slug, name, sub).to_lowercase()
            };
            let model_terms: Vec<_> = terms.iter().copied().filter(|term| {
                !provider_words.contains(term) && (!provider_text.contains(term) || provider.probe.models.iter().any(|model| model_safe(model) && model_text(model).contains(term)))
            }).collect();
            let mut listed = Vec::new();
            let mut omitted = if model_terms.is_empty() {
                let full = matches!(provider.driver.as_str(), "codex" | "claudeAgent" | "muse" | "grok");
                let mut current = 0;
                for model in &provider.probe.models {
                    let show_current = if model.is_legacy.unwrap_or(false) { false } else { current += 1; full || current <= 8 };
                    if show_current || model.is_custom || (provider.instance_id == inherited.instance_id && model.slug == inherited.model) {
                        listed.push(model);
                    }
                }
                provider.probe.models.len() - listed.len()
            } else {
                let matches: Vec<_> = provider.probe.models.iter().filter(|model| model_safe(model) && model_terms.iter().all(|term| model_text(model).contains(term))).collect();
                let exact = |model: &&goat2_contracts::ServerProviderModel| terms.iter().any(|term| model.slug.to_lowercase() == *term);
                listed.extend(matches.iter().copied().filter(exact));
                listed.extend(matches.iter().copied().filter(|model| !exact(model)).take(8));
                matches.len() - listed.len()
            };
            let before = listed.len();
            // The label is redacted as text below; a label equal to a short secret drops the model.
            listed.retain(|model| model_safe(model));
            omitted += before - listed.len();
            let models: Vec<_> = listed.iter().map(|model| {
                let mut row = json!({"id": model.slug});
                if model.name.to_lowercase() != model.slug.to_lowercase() { row["label"] = json!(model.name); }
                if model.is_custom { row["custom"] = json!(true); }
                if let Some(descriptors) = model.capabilities.as_ref().and_then(|c| c.option_descriptors.as_ref()).filter(|d| !d.is_empty()) {
                    let options: Vec<_> = descriptors.iter().filter(|descriptor| match descriptor {
                        ProviderOptionDescriptor::Select { id, options, .. } => safe(id) && options.iter().all(|choice| safe(&choice.id)),
                        ProviderOptionDescriptor::Boolean { id, .. } => safe(id),
                    }).map(|descriptor| match descriptor {
                        ProviderOptionDescriptor::Select { id, options, current_value, .. } => {
                            let mut value = json!({"id": id, "values": options.iter().map(|choice| &choice.id).collect::<Vec<_>>()});
                            if let Some(default) = current_value.as_ref().filter(|v| !v.is_empty() && options.iter().any(|choice| &choice.id == *v)).or_else(|| options.iter().find(|choice| choice.is_default == Some(true)).map(|choice| &choice.id)) { value["default"] = json!(default); }
                            value
                        }
                        ProviderOptionDescriptor::Boolean { id, current_value, .. } => {
                            let mut value = json!({"id": id, "values": [false, true]});
                            if let Some(default) = current_value { value["default"] = json!(default); }
                            value
                        }
                    }).collect();
                    row["options"] = json!(options);
                }
                row
            }).collect();
            let mut constraints = Vec::new();
            if remote_machine.is_none()
                && self.inner.providers.check_listed(provider.instance_id.as_str()).is_err()
            {
                constraints.push("Provider instance is not available.");
            }
            if !provider.enabled { constraints.push("Provider instance is disabled."); }
            else {
                if remote_machine.is_none()
                    && self.inner.providers.factory_for_start(provider.instance_id.as_str()).is_err()
                {
                    constraints.push("Provider driver is unavailable.");
                }
                if !provider.probe.installed { constraints.push("Provider executable is not installed."); }
                if provider.probe.status != ServerProviderState::Ready { constraints.push("Provider is not ready."); }
                if provider.probe.auth.status == ServerProviderAuthStatus::Unauthenticated { constraints.push("Provider is not authenticated."); }
            }
            if caller.kind == ThreadKind::Worker { constraints.push("A worker thread cannot start children."); }
            let can_run = constraints.is_empty();
            let mut row = json!({
                "providerInstanceId": provider.instance_id, "driverKind": provider.driver,
                "displayName": display_name, "models": models,
                "executionLocation": provider.capabilities.sessions.execution_location,
                "followUp": {"supported": provider.capabilities.sessions.follow_up.supported},
                "planMode": provider.plan_mode,
                "canRunChildTask": can_run, "canRunCrossProviderChildTask": can_run,
                "constraints": constraints,
            });
            if let Some(raw_reason) = &provider.capabilities.sessions.follow_up.reason
                && !short.iter().any(|s| s == raw_reason)
            {
                // Redact stored secrets first (before generic log redaction can chop them and
                // before truncation can cut through a secret and leave a prefix).
                let reason = crate::worktree::redact::redact_log_text(&provider_redact(
                    raw_reason, &secrets,
                ));
                let mut units = 0;
                let reason: String = reason
                    .chars()
                    .take_while(|c| {
                        units += c.len_utf16();
                        units <= 1000
                    })
                    .collect();
                if !short.contains(&reason) {
                    row["followUp"]["reason"] = json!(reason);
                }
            }
            if omitted > 0 { row["omittedModels"] = json!(omitted); }
            row
        }).collect();
        let mut answer = json!({
            "parentThreadId": card.id,
            "inheritedProviderInstanceId": safe(inherited.instance_id.as_str()).then_some(&inherited.instance_id),
            "inheritedModel": safe(&inherited.model).then_some(&inherited.model),
            "inheritedOptions": inherited_options,
            "runtimeMode": card.engine.runtime_mode,
            "interactionMode": if self.is_thread_in_plan_mode(&card.id) { "plan" } else { "default" },
            "providers": rows,
            "features": {"appOwnedSubagents": true, "asyncPolling": true, "cancellation": false,
                "batchThreadCreation": false, "threadManagement": true, "incrementalThreadRead": false,
                "scheduledTasks": false, "maxBatchThreads": 0, "taskForceStop": false}
        });
        if let Some(machine) = remote_machine {
            answer["machine"] = json!(machine);
        }
        redact_provider_value(&mut answer, &secrets);
        SurfaceResult::ok(answer)
    }

    async fn authorize_terminal_operate(
        &self,
        caller: &Caller,
        path: &str,
        handle: Option<&str>,
    ) -> Result<(), SurfaceResult> {
        super::mcp_terminal::authorize_operate(self, caller, path, handle).await
    }

    async fn terminal_list(
        &self,
        caller: &Caller,
        args: crate::api::TerminalListArgs,
    ) -> SurfaceResult {
        super::mcp_terminal::list(self, caller, args).await
    }

    async fn terminal_read(
        &self,
        caller: &Caller,
        args: crate::api::TerminalReadArgs,
    ) -> SurfaceResult {
        super::mcp_terminal::read(self, caller, args).await
    }

    async fn terminal_open(
        &self,
        caller: &Caller,
        args: crate::api::TerminalOpenArgs,
    ) -> SurfaceResult {
        super::mcp_terminal::open(self, caller, args).await
    }

    async fn terminal_write(
        &self,
        caller: &Caller,
        args: crate::api::TerminalWriteArgs,
    ) -> SurfaceResult {
        super::mcp_terminal::write(self, caller, args).await
    }

    async fn terminal_clear(
        &self,
        caller: &Caller,
        args: crate::api::TerminalHandleKeyedArgs,
    ) -> SurfaceResult {
        super::mcp_terminal::clear(self, caller, args).await
    }

    async fn terminal_restart(
        &self,
        caller: &Caller,
        args: crate::api::TerminalHandleKeyedArgs,
    ) -> SurfaceResult {
        super::mcp_terminal::restart(self, caller, args).await
    }

    async fn terminal_close(
        &self,
        caller: &Caller,
        args: crate::api::TerminalHandleKeyedArgs,
    ) -> SurfaceResult {
        super::mcp_terminal::close(self, caller, args).await
    }

    async fn worktree_list(
        &self,
        caller: &Caller,
        args: crate::api::WorktreeListArgs,
    ) -> SurfaceResult {
        // Only the caller's own thread or its own child (as workspace_root and thread.read):
        // another thread is refused before its card, project or worktree is read or git runs.
        let card = if outside_client_for_caller(caller).is_some() {
            let Some(id) = args.thread_id.as_ref() else {
                return err(
                    ErrorCode::InvalidRequest,
                    "target_required",
                    "Pass threadId: this MCP client is not running inside a GOAT thread.",
                );
            };
            match self.inner.store.card(id) {
                Some(card) => card,
                None => {
                    return err(ErrorCode::NotFound, "thread_not_found", "Thread not found");
                }
            }
        } else {
            match args.thread_id.as_ref() {
                Some(id) if id != &caller.thread_id => match self.own_child(caller, id) {
                    Ok(card) => card,
                    Err(refusal) => return *refusal,
                },
                _ => match self.inner.store.card(&caller.thread_id) {
                    Some(card) => card,
                    None => {
                        return err(ErrorCode::NotFound, "thread_not_found", "Thread not found");
                    }
                },
            }
        };
        let Some(project_id) = card.project_id.as_ref() else {
            return err(
                ErrorCode::NotFound,
                "project_not_found",
                "Project not found",
            );
        };
        let projects = match &self.inner.projects {
            Ok(projects) => projects,
            Err(_) => {
                return err(
                    ErrorCode::Unavailable,
                    "projects_unavailable",
                    "Projects service unavailable",
                );
            }
        };
        let Some(project) = projects.get(project_id, false) else {
            return err(
                ErrorCode::NotFound,
                "project_not_found",
                "Project not found",
            );
        };
        let root = project.workspace_root.as_str().to_owned();
        let has_worktree = card.workspace.as_ref().is_some_and(|w| {
            w.mode == goat2_contracts::ThreadEnvMode::Worktree
                || w.worktree_path
                    .as_deref()
                    .is_some_and(|p| !p.trim().is_empty())
        });
        let cwd = if has_worktree {
            match crate::worktree::wiring::resolve_thread_cwd(&card).await {
                Ok(path) => path,
                Err(e @ crate::worktree::wiring::WorktreeCwdError::WorktreeMissing { .. }) => {
                    return err(ErrorCode::Unavailable, "worktree_missing", e.to_string());
                }
                Err(e) => {
                    return err(
                        ErrorCode::Unavailable,
                        "workspace_unavailable",
                        e.to_string(),
                    );
                }
            }
        } else {
            root
        };
        let request = crate::vcs_refs::ListRefsRequest {
            cwd,
            query: args.query.map(|q| q.as_str().to_owned()),
            cursor: args.cursor,
            limit: args.limit,
            ref_kind: args.ref_kind,
            include_matching_remote_refs: args.include_matching_remote_refs.unwrap_or(false),
        };
        let listing_cwd = request.cwd.clone();
        match tokio::task::spawn_blocking(move || crate::vcs_refs::list_refs(&request)).await {
            Ok(Ok(result)) => {
                let mut value = json!(result);
                if result.is_repo {
                    let records = match crate::worktree::list::list_worktrees(
                        &crate::worktree::git::Git::default(),
                        "worktree.list",
                        std::path::Path::new(&listing_cwd),
                    )
                    .await
                    {
                        Ok(records) => records,
                        Err(error) => {
                            return err(
                                ErrorCode::Unavailable,
                                "refs_unavailable",
                                error.to_string(),
                            );
                        }
                    };
                    if let Some(refs) = value["refs"].as_array_mut() {
                        for reference in refs {
                            if reference["isRemote"] == true {
                                continue;
                            }
                            let Some(name) = reference["name"].as_str() else {
                                continue;
                            };
                            if let Some(record) = records.iter().find(|r| {
                                !r.prunable && r.branch.as_deref() == Some(name) && r.path.exists()
                            }) {
                                reference["worktreePath"] = json!(record.path);
                            }
                        }
                    }
                }
                SurfaceResult::ok(value)
            }
            Ok(Err(e)) => err(ErrorCode::Unavailable, "refs_unavailable", e.to_string()),
            Err(e) => err(ErrorCode::Unavailable, "refs_unavailable", e.to_string()),
        }
    }
    async fn worktree_inventory(
        &self,
        caller: &Caller,
        args: crate::api::WorktreeInventoryArgs,
    ) -> SurfaceResult {
        let repo = args.repo.as_deref().map(std::path::Path::new);
        let ctx = match self.caller_inventory_context(caller, repo) {
            Ok(ctx) => ctx,
            Err(refusal) => return *refusal,
        };
        let git = crate::worktree::git::Git::default();
        match crate::worktree::inventory::scan(&git, &ctx, repo).await {
            Ok(facts) => {
                let entries: Vec<_> = facts.into_iter().map(|f| f.entry).collect();
                // Sent as the host serializes it: WorktreeMcpInventoryResult's ProjectText would
                // trim a real path that ends in a space (review P2). tests/mcp_worktree.rs checks
                // the shape still decodes as the contract type.
                SurfaceResult::ok(json!({"worktrees": entries}))
            }
            Err(error) => inventory_error(error),
        }
    }
    async fn authorize_worktree_remove(
        &self,
        caller: &Caller,
        _: &crate::api::WorktreeRemoveArgs,
    ) -> Result<(), SurfaceError> {
        self.authorize_worktree_remover(caller)
            .map_err(|error| *error)
    }
    async fn worktree_remove(
        &self,
        caller: &Caller,
        args: crate::api::WorktreeRemoveArgs,
    ) -> SurfaceResult {
        use crate::worktree::remove_host::{
            RemoveRefusal, RemoveRequest, host_remove_worktree_with_path,
        };
        let _guard = match self.fence(caller).await {
            Ok(g) => g,
            Err(e) => return *e,
        };
        if let Err(e) = self.authorize_worktree_remover(caller) {
            return (*e).into();
        }
        let explicit_path = args.path.is_some();
        let mut selected_path = args.path;
        if let Some(id) = &args.thread_id {
            let target = self
                .inner
                .store
                .card(&ThreadId::from(id.as_str()))
                .and_then(|card| card.workspace)
                .and_then(|workspace| workspace.worktree_path);
            let Some(target) = target else {
                return err(
                    ErrorCode::NotFound,
                    "not_a_worktree",
                    "Thread has no worktree",
                );
            };
            let ctx = match crate::worktree::inventory::host_context(self) {
                Ok(ctx) => ctx,
                Err(error) => {
                    return err(
                        ErrorCode::Unavailable,
                        "not_available",
                        format!("{error:?}"),
                    );
                }
            };
            if !crate::worktree::directory::is_managed_worktree_path(
                std::path::Path::new(&target),
                &ctx.managed_roots,
            ) {
                return err(
                    ErrorCode::NotFound,
                    "not_a_worktree",
                    "Thread worktree is outside managed worktrees",
                );
            }
            selected_path = Some(target);
        }
        let ctx = match crate::worktree::inventory::host_context(self) {
            Ok(ctx) => ctx,
            Err(error) => {
                return err(
                    ErrorCode::Unavailable,
                    "not_available",
                    format!("{error:?}"),
                );
            }
        };
        let target = selected_path.as_deref().map(std::path::Path::new);
        let facts = match crate::worktree::inventory::scan(
            &crate::worktree::git::Git::default(),
            &ctx,
            None,
        )
        .await
        {
            Ok(facts) => facts,
            Err(error) => {
                return err(
                    ErrorCode::Unavailable,
                    "not_available",
                    format!("{error:?}"),
                );
            }
        };
        let real =
            |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let selected =
            target.and_then(|path| facts.iter().find(|f| real(&f.entry.path) == real(path)));
        if selected.is_none() {
            return err(
                ErrorCode::NotFound,
                "not_a_worktree",
                "Not a worktree of a GOAT project",
            );
        }
        if explicit_path
            && let (Some(path), Some(facts)) = (target, selected)
            && path != facts.entry.path
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_request",
                format!(
                    "{} is an alias of the worktree at {}. Pass the worktree's own path.",
                    path.display(),
                    facts.entry.path.display()
                ),
            );
        }
        let bound: Vec<_> = selected
            .into_iter()
            .flat_map(|f| &f.entry.threads)
            .filter(|t| !t.archived)
            .map(|t| t.thread_id.clone())
            .collect();
        let request = RemoveRequest {
            path: selected.map(|facts| facts.entry.path.clone()),
            thread_id: None,
            force: args.force.unwrap_or(false),
            delete_branch: args.delete_branch.unwrap_or(false),
            delete_unsaved_branch: args.delete_unsaved_branch.unwrap_or(false),
            cleanup: false,
            // P5-W's host receipt is for the UI's keyed command; MCP settles through its own
            // durable router key (a removal stopped mid-way replays as unknown from that row).
            pending: None,
        };
        // Right before the removal: the Pool brain deadline of this call still holds.
        if let Some(refusal) = crate::bot::pool_brain::call_deadline_refusal() {
            return refusal;
        }
        match host_remove_worktree_with_path(self, &request).await {
            Ok((path, result)) => {
                let mut value = json!(result);
                value["path"] = json!(path);
                if !bound.is_empty() {
                    let branch = if result.branch_deleted {
                        "was deleted"
                    } else if result.branch.is_some() {
                        "was kept"
                    } else {
                        "was absent"
                    };
                    let ids = bound.join(", ");
                    let subject = if ids.encode_utf16().count() > 700 {
                        format!("{} bound threads still point", bound.len())
                    } else {
                        format!("Thread {ids} still points")
                    };
                    value["notes"].as_array_mut().expect("notes array").push(json!(format!(
                        "{subject} at this path; the removed worktree's branch {branch}. Restore the checkout before running the thread again."
                    )));
                }
                SurfaceResult::ok(value)
            }
            Err(e) => {
                let (code, reason, message) = match e {
                    e @ RemoveRefusal::RemoteBranchDeletionUnsupported => (
                        ErrorCode::FailedPrecondition,
                        "remote_branch_delete_unsupported",
                        e.message().to_owned(),
                    ),
                    RemoveRefusal::Busy(m) => (ErrorCode::FailedPrecondition, "busy", m),
                    RemoveRefusal::MainCheckout(m) => {
                        (ErrorCode::FailedPrecondition, "main_checkout", m)
                    }
                    RemoveRefusal::ProjectFolder(m) => {
                        (ErrorCode::FailedPrecondition, "project_folder", m)
                    }
                    RemoveRefusal::UnsavedWork(m) => {
                        (ErrorCode::FailedPrecondition, "unsaved_work", m)
                    }
                    RemoveRefusal::InUse(m) => (ErrorCode::Conflict, "in_use", m),
                    RemoveRefusal::NotAWorktree(m) => (ErrorCode::NotFound, "not_a_worktree", m),
                    RemoveRefusal::Unavailable(m) => (ErrorCode::Unavailable, "not_available", m),
                    RemoveRefusal::DefaultBranch(m) => {
                        (ErrorCode::FailedPrecondition, "default_branch", m)
                    }
                    // Only P5-W's keyed host receipt raises this (a reused receipt key with other
                    // arguments); the MCP path is unkeyed there, so it is mapped as the UI maps it.
                    RemoveRefusal::Conflict(m) => (ErrorCode::Conflict, "idempotency_conflict", m),
                    RemoveRefusal::Unknown(m) => (ErrorCode::UnknownOutcome, "unknown_outcome", m),
                    RemoveRefusal::BrainFenced(m) => {
                        (ErrorCode::FailedPrecondition, "brain_fenced", m)
                    }
                };
                err(code, reason, message)
            }
        }
    }
    async fn authorize_worktree_cleanup(
        &self,
        caller: &Caller,
        args: &crate::api::WorktreeCleanupArgs,
    ) -> Result<(), SurfaceError> {
        if args.dry_run {
            Ok(())
        } else {
            self.authorize_worktree_remover(caller)
                .map_err(|error| *error)
        }
    }
    async fn worktree_cleanup(
        &self,
        caller: &Caller,
        args: crate::api::WorktreeCleanupArgs,
    ) -> SurfaceResult {
        let _guard = if args.dry_run {
            None
        } else {
            if let Err(error) = self.authorize_worktree_remover(caller) {
                return (*error).into();
            }
            match self.fence(caller).await {
                Ok(guard) => Some(guard),
                Err(error) => return *error,
            }
        };
        let repo = args.repo.as_deref().map(std::path::Path::new);
        let ctx = match self.caller_inventory_context(caller, repo) {
            Ok(ctx) => ctx,
            Err(refusal) => return *refusal,
        };
        let git = crate::worktree::git::Git::default();
        let swept = if args.dry_run {
            crate::worktree::inventory::cleanup_preview(&git, &ctx, repo).await
        } else {
            if let Some(refusal) = crate::bot::pool_brain::call_deadline_refusal() {
                return refusal;
            }
            crate::worktree::remove_host::host_cleanup_sweep(self, &ctx, repo).await
        };
        match swept {
            Ok(preview) => {
                // Unconverted for the same reason as worktree_inventory.
                SurfaceResult::ok(json!({
                    "dryRun": args.dry_run,
                    "removed": preview.removed,
                    "kept": preview.kept,
                    "remaining": 0,
                }))
            }
            Err(error) => inventory_error(error),
        }
    }
    async fn workspace_search(&self, caller: &Caller, args: WorkspaceSearchArgs) -> SurfaceResult {
        use crate::mcp::workspace_path::{
            AgentPathError, agent_workspace_path, valid_agent_relative_path,
        };
        use goat2_contracts::project_search::{
            ProjectSearchContentsInput, ProjectSearchEntriesInput,
        };
        if !args.valid() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "Invalid workspace search",
            );
        }
        let (root, known) = match self
            .workspace_root(caller, args.thread_id.as_ref(), args.project_id.as_ref())
            .await
        {
            Ok(v) => v,
            Err(e) => return *e,
        };
        if let Err(refusal) = workspace_root_answers(&root).await {
            return refusal;
        }
        let data_dir = self.inner.opts.data_dir.clone();
        match tokio::task::spawn_blocking(move || {
            if !crate::files::file_io::known_workspace(&root, &known) {
                return err(
                    ErrorCode::PermissionDenied,
                    "workspace_path_outside_root",
                    "Unknown workspace",
                );
            }
            let cwd = match goat2_contracts::ProjectText::parse(&root) {
                Ok(cwd) => cwd,
                Err(_) => return internal("Invalid workspace root"),
            };
            let private = match private_data(&data_dir) {
                Ok(private) => private,
                Err(refusal) => return *refusal,
            };
            let Ok(root_real) = std::fs::canonicalize(&root) else {
                return agent_path_refusal(AgentPathError::Invalid);
            };
            // A workspace in the private part of the data folder (its worktrees/ container and
            // project folders included) is never searched.
            if private.contains(&root_real, &root_real) {
                return err(
                    ErrorCode::FailedPrecondition,
                    "workspace_contains_host_data",
                    "Search is not available in GOAT's data folder; pick a narrower workspace",
                );
            }
            // The walk itself never enters the data folder (files::search ..._excluding, by path
            // and identity), so neither matches nor the truncated flag depend on what it holds.
            // This filter stays as a second guard; what it drops for being private does not set
            // truncated, so the flag still says nothing about the data folder.
            enum Keep {
                Yes,
                Private,
                Other,
            }
            let keep = |path: &str| {
                if !valid_agent_relative_path(path, false) {
                    return Keep::Other;
                }
                let parent = path.rsplit_once('/').map_or("", |(parent, _)| parent);
                let resolve = |relative: &str| {
                    agent_workspace_path(std::path::Path::new(&root), relative, false)
                };
                match (resolve(path), parent.is_empty()) {
                    (Err(_), _) => Keep::Other,
                    (Ok(target), _) if private.contains(&root_real, &target.path) => Keep::Private,
                    (Ok(_), true) => Keep::Yes,
                    (Ok(_), false) => match resolve(parent) {
                        Ok(folder) if private.contains(&root_real, &folder.path) => Keep::Private,
                        Ok(_) => Keep::Yes,
                        Err(_) => Keep::Other,
                    },
                }
            };
            let internal_dir = Some(data_dir.as_path());
            let service = crate::files::FilesService::shared();
            let limit = u64::from(args.limit.unwrap_or(100));
            if args.kind.as_deref() == Some("content") {
                let input = ProjectSearchContentsInput {
                    cwd,
                    query: args.query,
                    limit,
                    case_sensitive: args.case_sensitive.unwrap_or(false),
                    whole_word: args.whole_word.unwrap_or(false),
                    use_regex: args.use_regex.unwrap_or(false),
                };
                match service.search_contents_excluding(&input, internal_dir) {
                    Ok(mut result) => {
                        let mut dropped = false;
                        result
                            .matches
                            .retain(|item| match keep(item.path.as_str()) {
                                Keep::Yes => true,
                                Keep::Private => false,
                                Keep::Other => {
                                    dropped = true;
                                    false
                                }
                            });
                        result.truncated |= dropped;
                        SurfaceResult::ok(json!(result))
                    }
                    Err(failure) => {
                        let e = failure.to_command_error();
                        SurfaceResult::err(e.code, &e.reason, e.message, e.retryable)
                    }
                }
            } else {
                let input = ProjectSearchEntriesInput {
                    cwd,
                    query: args.query,
                    limit,
                    kind: None,
                    image_only: None,
                };
                match service.search_entries_excluding(&input, internal_dir) {
                    Ok(mut result) => {
                        let mut dropped = false;
                        result
                            .entries
                            .retain(|item| match keep(item.path.as_str()) {
                                Keep::Yes => true,
                                Keep::Private => false,
                                Keep::Other => {
                                    dropped = true;
                                    false
                                }
                            });
                        result.truncated |= dropped;
                        result
                            .entries
                            .sort_by(|a, b| a.path.as_str().cmp(b.path.as_str()));
                        SurfaceResult::ok(json!(result))
                    }
                    Err(failure) => {
                        let e = failure.to_command_error();
                        SurfaceResult::err(e.code, &e.reason, e.message, e.retryable)
                    }
                }
            }
        })
        .await
        {
            Ok(result) => result,
            Err(_) => internal("Workspace search failed"),
        }
    }

    async fn authorize_workspace_write(
        &self,
        caller: &Caller,
        args: &WorkspaceWriteArgs,
    ) -> Result<(), SurfaceError> {
        self.workspace_write_root(caller, args)
            .await
            .map(|_| ())
            .map_err(|failure| match *failure {
                SurfaceResult::Error { error } => error,
                _ => SurfaceError::new(
                    ErrorCode::Internal,
                    "internal",
                    "Authorization failed",
                    false,
                ),
            })
    }

    async fn workspace_write(&self, caller: &Caller, args: WorkspaceWriteArgs) -> SurfaceResult {
        use crate::files::file_io::{self, FileFailure};
        use crate::mcp::workspace_path::{
            AgentPathError, agent_workspace_path, valid_agent_relative_path,
        };
        if !args.valid()
            || args.client_request_id.is_empty()
            || args.contents.len() > 32768
            || args.path.len() > 4096
            || args.path.trim().is_empty()
            || !valid_agent_relative_path(&args.path, false)
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "Invalid workspace write",
            );
        }
        let (root, known) = match self.workspace_write_root(caller, &args).await {
            Ok(root) => root,
            Err(e) => return *e,
        };
        if let Err(refusal) = workspace_root_answers(&root).await {
            return refusal;
        }
        let internal_dir = self.inner.opts.data_dir.clone();
        // Captured here: the blocking thread below does not see this task's call deadline.
        let brain_deadline = goat2_host_ports::brain_deadline::call_brain_deadline();
        match tokio::task::spawn_blocking(move || {
            if !file_io::known_workspace(&root, &known) {
                return err(
                    ErrorCode::PermissionDenied,
                    "workspace_path_outside_root",
                    "Unknown workspace",
                );
            }
            let target = match agent_workspace_path(std::path::Path::new(&root), &args.path, true) {
                Ok(target) => target,
                Err(e) => return agent_path_refusal(e),
            };
            match private_data(&internal_dir) {
                Ok(private) if private.contains(&target.root, &target.path) => {
                    return private_data_refusal();
                }
                Ok(_) => {}
                Err(refusal) => return *refusal,
            }
            let Some(relative) = target
                .path
                .strip_prefix(&target.root)
                .ok()
                .and_then(|p| p.to_str())
                .map(|p| p.replace(std::path::MAIN_SEPARATOR, "/"))
                .filter(|p| !p.is_empty())
            else {
                return agent_path_refusal(AgentPathError::Invalid);
            };
            let Some(cwd) = target.root.to_str() else {
                return agent_path_refusal(AgentPathError::Invalid);
            };
            let format = if let Some(version) = args.expected_version.as_deref() {
                let range = goat2_contracts::workspace_files::WorkspaceFileRange {
                    offset: 0,
                    length: 32768,
                };
                match file_io::read_anchored(
                    &target.root,
                    &relative,
                    Some(range),
                    Some(&internal_dir),
                    256 * 1024 - 4096,
                ) {
                    Ok(file) if file.version.as_deref() == Some(version) => {
                        if file.text_format.as_ref().is_some_and(|format| {
                            format.encoding
                                != goat2_contracts::workspace_files::WorkspaceTextEncoding::Utf8
                                || format.line_ending
                                    == goat2_contracts::workspace_files::WorkspaceLineEnding::Mixed
                        }) {
                            return err(
                                ErrorCode::FailedPrecondition,
                                "unsupported_text_format",
                                "This text format cannot be saved safely",
                            );
                        }
                        args.text_format.clone().or(file.text_format)
                    }
                    Ok(_) | Err(FileFailure::DeletedOnDisk) => {
                        return err(
                            ErrorCode::Conflict,
                            "changed_on_disk",
                            "The file changed or was deleted. Read it again before saving.",
                        );
                    }
                    Err(failure) => {
                        let e = failure.to_command_error();
                        return err(e.code, &e.reason, e.message);
                    }
                }
            } else {
                args.text_format.clone()
            };
            let encoded_size = match &format {
                None => args.contents.len(),
                Some(format) => {
                    let normalized = args.contents.replace("\r\n", "\n").replace('\r', "\n");
                    let extra = if format.line_ending
                        == goat2_contracts::workspace_files::WorkspaceLineEnding::Crlf
                    {
                        normalized.bytes().filter(|b| *b == b'\n').count()
                    } else {
                        0
                    };
                    normalized.len() + extra + if format.bom { 3 } else { 0 }
                }
            };
            if encoded_size > 32768 {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "Encoded contents exceed 32768 bytes",
                );
            }
            // Right before the write: the Pool brain deadline of this call still holds.
            if brain_deadline.is_some_and(|d| d.passed()) {
                return crate::bot::pool_brain::deadline_refusal();
            }
            let result = match args.expected_version.as_deref() {
                None => file_io::create(cwd, &relative, &args.contents, format.as_ref()),
                Some(version) => file_io::write(
                    cwd,
                    &relative,
                    &args.contents,
                    Some(version),
                    format.as_ref(),
                ),
            };
            // The Files tab's name search walks this workspace again (lane P3-F).
            if result.is_ok() {
                crate::files::FilesService::shared().search_written(cwd);
            }
            match result {
                Ok(written) => match written.version {
                    Some(version) => SurfaceResult::ok(
                        json!({"path": written.relative_path, "version": version}),
                    ),
                    None => err(
                        ErrorCode::Internal,
                        "outcome_unknown",
                        "The saved file has no version",
                    ),
                },
                Err(failure) => {
                    let conflict = matches!(
                        failure,
                        FileFailure::ChangedOnDisk | FileFailure::DeletedOnDisk
                    );
                    let e = failure.to_command_error();
                    err(
                        if conflict {
                            ErrorCode::Conflict
                        } else {
                            e.code
                        },
                        &e.reason,
                        e.message,
                    )
                }
            }
        })
        .await
        {
            Ok(result) => result,
            Err(_) => internal("Workspace write failed"),
        }
    }

    async fn workspace_read(&self, caller: &Caller, args: WorkspaceReadArgs) -> SurfaceResult {
        use crate::files::file_io::{self, FileFailure};
        use crate::mcp::workspace_path::{
            AgentPathError, agent_workspace_path, valid_agent_relative_path,
        };
        if !valid_agent_relative_path(&args.path, false)
            || args.path.len() > 4096
            || args.path.trim().is_empty()
            || args.max_bytes.is_some_and(|n| !(1..=32768).contains(&n))
            || args.offset.is_some_and(|n| n > 9_007_199_254_740_991)
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "Invalid workspace path or page range",
            );
        }
        let (root, known) = match self
            .workspace_root(caller, args.thread_id.as_ref(), args.project_id.as_ref())
            .await
        {
            Ok(v) => v,
            Err(e) => return *e,
        };
        if let Err(refusal) = workspace_root_answers(&root).await {
            return refusal;
        }
        let internal_dir = self.inner.opts.data_dir.clone();
        let result = tokio::task::spawn_blocking(move || {
            if !file_io::known_workspace(&root, &known) {
                return err(
                    ErrorCode::PermissionDenied,
                    "workspace_path_outside_root",
                    "Unknown workspace",
                );
            }
            let target = match agent_workspace_path(std::path::Path::new(&root), &args.path, true) {
                Ok(target) => target,
                Err(e) => return agent_path_refusal(e),
            };
            // read_anchored allows the whole worktrees/ folder; only an individual managed
            // worktree that is the workspace itself may be read (pre-merge review).
            match private_data(&internal_dir) {
                Ok(private) if private.contains(&target.root, &target.path) => {
                    return private_data_refusal();
                }
                Ok(_) => {}
                Err(refusal) => return *refusal,
            }
            if !target.exists {
                return err(ErrorCode::NotFound, "not_found", "File not found");
            }
            // Read the resolved file the check approved, as a path inside the resolved root.
            let Some(resolved) = target
                .path
                .strip_prefix(&target.root)
                .ok()
                .and_then(|p| p.to_str())
                .map(|p| p.replace(std::path::MAIN_SEPARATOR, "/"))
                .filter(|p| !p.is_empty())
            else {
                return agent_path_refusal(AgentPathError::Invalid);
            };
            // The read holds the resolved root and opens the file one name at a time without
            // following links (file_io::read_anchored), so a link swapped in after the check above
            // fails the read instead of leading outside the workspace or into .git (review r3 P1).
            let range = goat2_contracts::workspace_files::WorkspaceFileRange {
                offset: args.offset.unwrap_or(0),
                length: args.max_bytes.unwrap_or(8192),
            };
            match file_io::read_anchored(
                &target.root,
                &resolved,
                Some(range),
                Some(&internal_dir),
                256 * 1024 - 4096,
            ) {
                Ok(file) => {
                    let mut value = json!({
                        "path": file.relative_path,
                        "contents": file.contents,
                        "byteLength": file.byte_length,
                        "offset": file.offset.unwrap_or(0),
                        "nextOffset": file.next_offset.unwrap_or(0),
                        "eof": !file.truncated,
                        "exists": true,
                    });
                    if let Some(format) = file.text_format {
                        value["textFormat"] = json!(format);
                    }
                    if let Some(version) = file.version {
                        value["version"] = json!(version);
                    }
                    SurfaceResult::ok(value)
                }
                // Removed after the check: the same not_found a missing file gets.
                Err(FileFailure::DeletedOnDisk) => {
                    err(ErrorCode::NotFound, "not_found", "File not found")
                }
                Err(failure) => {
                    let e = failure.to_command_error();
                    err(e.code, &e.reason, e.message)
                }
            }
        })
        .await;
        match result {
            Ok(value) => value,
            Err(_) => internal(FileFailure::OperationFailed.to_command_error().message),
        }
    }

    async fn workspace_list(&self, caller: &Caller, args: WorkspaceListArgs) -> SurfaceResult {
        use crate::mcp::workspace_path::{agent_workspace_path, valid_agent_relative_path};
        let path = args.path.unwrap_or_default();
        if !valid_agent_relative_path(&path, true)
            || path.len() > 4096
            || args.limit.is_some_and(|n| !(1..=200).contains(&n))
            || args.cursor.as_ref().is_some_and(|c| c.len() > 8192)
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "Invalid workspace path or page",
            );
        }
        let (root, known) = match self
            .workspace_root(caller, args.thread_id.as_ref(), args.project_id.as_ref())
            .await
        {
            Ok(v) => v,
            Err(e) => return *e,
        };
        if let Err(refusal) = workspace_root_answers(&root).await {
            return refusal;
        }
        let data_dir = self.inner.opts.data_dir.clone();
        let result = tokio::task::spawn_blocking(move || {
            if !crate::files::file_io::known_workspace(&root, &known) {
                return err(
                    ErrorCode::PermissionDenied,
                    "workspace_path_outside_root",
                    "Unknown workspace",
                );
            }
            // Resolve a missing folder too, so the data-folder guard answers before not_found and
            // a missing private folder cannot be told from an existing one (review B P2).
            let target = match agent_workspace_path(std::path::Path::new(&root), &path, true) {
                Ok(target) => target,
                Err(e) => return agent_path_refusal(e),
            };
            // Never list the host data folder or anything in it, even when the workspace contains
            // it (review r6 P1); a managed worktree that is itself the workspace lists normally.
            let private = match private_data(&data_dir) {
                Ok(private) => private,
                Err(refusal) => return *refusal,
            };
            if private.contains(&target.root, &target.path) {
                return private_data_refusal();
            }
            if !target.exists {
                return err(ErrorCode::NotFound, "not_found", "Path not found");
            }
            use sha2::{Digest, Sha256};
            let target_hash = format!(
                "{:x}",
                Sha256::digest(format!("{}\0{}", target.root.display(), path).as_bytes())
            );
            #[derive(serde::Serialize, serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Cursor {
                target: String,
                after: String,
            }
            let after = match args.cursor.as_deref() {
                Some(cursor) => match serde_json::from_str::<Cursor>(cursor) {
                    Ok(cursor) if cursor.target == target_hash => Some(cursor.after),
                    _ => {
                        return err(
                            ErrorCode::InvalidRequest,
                            "invalid_params",
                            "The cursor is invalid or belongs to another workspace or directory",
                        );
                    }
                },
                None => None,
            };
            let mut listing = match crate::files::FilesService::shared().list(&root, &path) {
                Ok(listing) => listing,
                Err(failure) => {
                    let e = failure.to_command_error();
                    return err(e.code, &e.reason, e.message);
                }
            };
            listing.entries.retain(|entry| {
                valid_agent_relative_path(&entry.path, false)
                    && agent_workspace_path(std::path::Path::new(&root), &entry.path, false)
                        .is_ok_and(|entry| !private.contains(&target.root, &entry.path))
            });
            listing.entries.sort_by(|a, b| a.path.cmp(&b.path));
            let basename = |path: &str| path.rsplit('/').next().unwrap_or("").to_owned();
            let ordered: Vec<_> = listing
                .entries
                .into_iter()
                .filter(|entry| {
                    after
                        .as_ref()
                        .is_none_or(|after| basename(&entry.path) > *after)
                })
                .collect();
            let mut page = Vec::new();
            for entry in &ordered {
                if page.len() >= args.limit.unwrap_or(100) as usize {
                    break;
                }
                page.push(entry.clone());
                let cursor = serde_json::to_string(&Cursor {
                    target: target_hash.clone(),
                    after: basename(&entry.path),
                })
                .expect("cursor serialization");
                if serde_json::to_vec(
                    &json!({"entries": page, "truncated": true, "nextCursor": cursor}),
                )
                .expect("listing serialization")
                .len()
                    > 256 * 1024
                {
                    page.pop();
                    break;
                }
            }
            let truncated = listing.truncated || page.len() < ordered.len();
            let next = if truncated {
                page.last().map(|entry| {
                    serde_json::to_string(&Cursor {
                        target: target_hash.clone(),
                        after: basename(&entry.path),
                    })
                    .expect("cursor serialization")
                })
            } else {
                None
            };
            SurfaceResult::ok(json!({"entries": page, "truncated": truncated, "nextCursor": next}))
        })
        .await;
        match result {
            Ok(value) => value,
            Err(e) => internal(e),
        }
    }

    async fn project_list(&self, _: &Caller, args: ProjectListArgs) -> SurfaceResult {
        if args.input.host.is_some() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "host is not supported",
            );
        }
        let projects = match &self.inner.projects {
            Ok(projects) => projects.list(false),
            Err(reason) => {
                return err(
                    ErrorCode::Unavailable,
                    "projects_unavailable",
                    format!("Projects service unavailable: {reason}"),
                );
            }
        };
        let detail = args.detail.unwrap_or_default();
        let total = projects.len();
        let start = usize::try_from(args.input.cursor.unwrap_or(0)).unwrap_or(usize::MAX);
        let limit = args.input.limit.unwrap_or(20) as usize;
        let candidates: Vec<_> = projects.iter().skip(start).take(limit).collect();
        let candidate_count = candidates.len();

        let build_payload = |packed: &[serde_json::Value]| {
            let returned = packed.len();
            let end = start.saturating_add(returned);
            let has_more = end < total;
            let next_cursor = has_more.then_some(end as u64);
            let truncated_by_budget = returned < candidate_count;
            json!({
                "projects": packed,
                "nextCursor": next_cursor,
                "detail": detail.as_str(),
                "returned": returned,
                "total": total,
                "hasMore": has_more,
                "truncatedByBudget": truncated_by_budget,
            })
        };

        let mut packed: Vec<serde_json::Value> = Vec::with_capacity(candidate_count);
        // Reserve envelope bytes plus small integer/boolean headroom for fast incremental packing.
        let mut used_bytes = build_payload(&[]).to_string().len() + 32;
        for project in candidates {
            let item = match detail {
                ListDetail::Summary => project_summary_json(project),
                ListDetail::Full => serde_json::to_value(project).expect("project serialization"),
            };
            let item_bytes = item.to_string().len();
            let added = item_bytes + usize::from(!packed.is_empty());
            if !packed.is_empty() && used_bytes + added > MCP_LIST_PAGE_MAX_BYTES {
                break;
            }
            used_bytes += added;
            packed.push(item);
        }
        let mut payload = build_payload(&packed);
        while packed.len() > 1 && payload.to_string().len() > MCP_LIST_PAGE_MAX_BYTES {
            packed.pop();
            payload = build_payload(&packed);
        }
        SurfaceResult::ok(payload)
    }

    async fn authorize_project_create(
        &self,
        caller: &Caller,
        _: &crate::api::ProjectCreateArgs,
    ) -> Result<(), SurfaceError> {
        authorize_project_creator(caller).map_err(|error| *error)
    }

    async fn project_create(
        &self,
        caller: &Caller,
        args: crate::api::ProjectCreateArgs,
    ) -> SurfaceResult {
        use crate::projects::frames::{FrameAnswer, HostThreads, ProjectFrame};
        use sha2::{Digest, Sha256};
        if let Err(error) = authorize_project_creator(caller) {
            return (*error).into();
        }
        let projects = match &self.inner.projects {
            Ok(projects) => projects.clone(),
            Err(reason) => {
                return err(
                    ErrorCode::Unavailable,
                    "projects_unavailable",
                    format!("Projects service unavailable: {reason}"),
                );
            }
        };
        let digest = Sha256::digest(
            serde_json::to_vec(&(
                caller.thread_id.as_str(),
                "project.create",
                &args.client_request_id,
            ))
            .expect("serializable key"),
        );
        let key = format!(
            "mcp-{}",
            digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        let mut frame = serde_json::to_value(&args.input).expect("serializable input");
        let fields = frame.as_object_mut().expect("project input object");
        fields.insert("type".into(), json!("create_project"));
        fields.insert("clientRequestId".into(), json!(key));
        let decoded = match ProjectFrame::decode(&frame).expect("create frame") {
            Ok(decoded) => decoded,
            Err(error) => {
                return SurfaceError {
                    code: error.code,
                    reason: error.reason,
                    message: error.message,
                    retryable: error.retryable,
                    details: error.details,
                }
                .into();
            }
        };
        let threads = HostThreads::new(self.clone());
        match tokio::task::spawn_blocking(move || decoded.run(&projects, &threads)).await {
            Ok(Ok(FrameAnswer::Created(result))) => SurfaceResult::ok(result),
            Ok(Err(error)) => SurfaceError {
                code: error.code,
                reason: error.reason,
                message: error.message,
                retryable: error.retryable,
                details: error.details,
            }
            .into(),
            Ok(Ok(_)) => internal("unexpected project frame answer"),
            Err(error) => internal(error),
        }
    }

    async fn authorize_project_update(
        &self,
        caller: &Caller,
        args: &crate::api::ProjectUpdateArgs,
    ) -> Result<(), SurfaceError> {
        if args.input.repository_actions_enabled.is_some() {
            return Err(SurfaceError::new(
                ErrorCode::PermissionDenied,
                "person_only",
                "Only a person can change repository actions",
                false,
            ));
        }
        authorize_project_updater(caller).map_err(|error| *error)
    }

    async fn project_update(
        &self,
        caller: &Caller,
        args: crate::api::ProjectUpdateArgs,
    ) -> SurfaceResult {
        use crate::projects::frames::{FrameAnswer, HostThreads, ProjectFrame};
        use sha2::{Digest, Sha256};
        if args.input.repository_actions_enabled.is_some() {
            return err(
                ErrorCode::PermissionDenied,
                "person_only",
                "Only a person can change repository actions",
            );
        }
        if let Err(error) = authorize_project_updater(caller) {
            return (*error).into();
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        if let Err(error) = authorize_project_updater(caller) {
            return (*error).into();
        }
        let projects = match &self.inner.projects {
            Ok(projects) => projects.clone(),
            Err(reason) => {
                return err(
                    ErrorCode::Unavailable,
                    "projects_unavailable",
                    format!("Projects service unavailable: {reason}"),
                );
            }
        };
        let digest = Sha256::digest(
            serde_json::to_vec(&(
                caller.thread_id.as_str(),
                "project.update",
                &args.client_request_id,
            ))
            .expect("serializable key"),
        );
        let key = format!(
            "mcp-{}",
            digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        let mut frame = serde_json::to_value(&args.input).expect("serializable input");
        let fields = frame.as_object_mut().expect("project input object");
        fields.insert("type".into(), json!("update_project"));
        fields.insert("clientRequestId".into(), json!(key));
        let decoded = match ProjectFrame::decode(&frame).expect("update frame") {
            Ok(decoded) => decoded,
            Err(error) => {
                return SurfaceError {
                    code: error.code,
                    reason: error.reason,
                    message: error.message,
                    retryable: error.retryable,
                    details: error.details,
                }
                .into();
            }
        };
        let threads = HostThreads::new(self.clone());
        match tokio::task::spawn_blocking(move || {
            let _fenced = _fenced;
            decoded.run(&projects, &threads)
        })
        .await
        {
            Ok(Ok(FrameAnswer::Project(result))) => SurfaceResult::ok(result),
            Ok(Err(error)) => SurfaceError {
                code: error.code,
                reason: if error.reason == "project_not_found" {
                    "not_found".into()
                } else {
                    error.reason
                },
                message: error.message,
                retryable: error.retryable,
                details: error.details,
            }
            .into(),
            Ok(Ok(_)) => internal("unexpected project frame answer"),
            Err(error) => internal(error),
        }
    }

    async fn project_read(
        &self,
        _: &Caller,
        args: goat2_contracts::ProjectReadInput,
    ) -> SurfaceResult {
        if args.host.is_some() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "host is not supported",
            );
        }
        let projects = match &self.inner.projects {
            Ok(projects) => projects,
            Err(reason) => {
                return err(
                    ErrorCode::Unavailable,
                    "projects_unavailable",
                    format!("Projects service unavailable: {reason}"),
                );
            }
        };
        match projects.get(&args.project_id, false) {
            Some(project) => SurfaceResult::ok(goat2_contracts::ProjectReadResult {
                project,
                host: None,
            }),
            None => err(ErrorCode::NotFound, "not_found", "Project not found"),
        }
    }

    async fn handoff_read(
        &self,
        thread: &ThreadId,
        handoff_id: &str,
    ) -> Result<HandoffObservation, SurfaceError> {
        let store = self.inner.store.clone();
        let thread = thread.clone();
        let request_id = RequestId::new(handoff_id.to_owned());
        tokio::task::spawn_blocking(move || -> Result<_, Box<SurfaceError>> {
            if store.fold(&thread).is_some_and(|fold| {
                fold.open_requests
                    .iter()
                    .any(|request| request.request_id == request_id)
            }) {
                return Ok(HandoffObservation::Pending);
            }
            // No request-id history index exists. Search backwards only after the fold says it is
            // closed or missing; never ask the actor, which may be busy or have no active run.
            let mut before = store.last_seq(&thread).unwrap_or(0).saturating_add(1);
            let mut outcome = None;
            while before > 1 {
                let page = store.read_page_cursor(&thread, before, 256).map_err(|_| {
                    Box::new(SurfaceError::new(
                        ErrorCode::Unavailable,
                        "log_unreadable",
                        "Cannot read the handoff",
                        true,
                    ))
                })?;
                let (lines, has_more, first_seq) = page;
                let first = first_seq.filter(|first| *first < before);
                for line in lines.into_iter().rev() {
                    match line.event {
                        LogEvent::RequestResolved(resolved)
                            if resolved.request_id == request_id && outcome.is_none() =>
                        {
                            outcome = Some(resolved.outcome)
                        }
                        LogEvent::RequestOpened(opened) if opened.request_id == request_id => {
                            return Ok(match outcome {
                                None => HandoffObservation::Pending,
                                Some(
                                    goat2_contracts::RequestOutcome::Decline
                                    | goat2_contracts::RequestOutcome::Cancel
                                    | goat2_contracts::RequestOutcome::Expired
                                    | goat2_contracts::RequestOutcome::Withdrawn,
                                ) => HandoffObservation::Cancelled,
                                Some(_) => HandoffObservation::Unknown,
                            });
                        }
                        _ => {}
                    }
                }
                match first {
                    Some(first) if has_more => before = first,
                    _ => break,
                }
            }
            Err(Box::new(SurfaceError::new(
                ErrorCode::NotFound,
                "not_found",
                "This thread has no handoff with that id",
                false,
            )))
        })
        .await
        .map_err(|_| {
            SurfaceError::new(
                ErrorCode::Unavailable,
                "log_unreadable",
                "Cannot read the handoff",
                true,
            )
        })?
        .map_err(|error| *error)
    }
    fn data_dir(&self) -> Option<std::path::PathBuf> {
        Some(self.inner.opts.data_dir.clone())
    }

    fn keys(&self) -> Option<crate::mcp::keys::KeysHandle> {
        Some(Host::keys(self))
    }

    fn grant(&self, token: &str) -> Option<McpGrant> {
        let matched = {
            let tokens = self.inner.tokens.lock().expect("tokens");
            // Scan all registered tokens without short-circuiting so map position does not leak via timing.
            let mut matched: Option<McpGrant> = None;
            for (expected, grant) in tokens.iter() {
                if crate::util::token_eq(token, expected) {
                    matched = Some(grant.clone());
                }
            }
            matched
        };
        if matched.is_some() {
            return matched;
        }
        if let Some(client_grant) = self.inner.client_tokens.verify(token) {
            self.inner.client_tokens.mark_used(&client_grant.token_id);
            return Some(McpGrant::outside_client(client_grant));
        }
        None
    }

    async fn caller(&self, grant: &McpGrant) -> Result<Caller, SurfaceError> {
        if self.is_shutting_down() {
            return Err(SurfaceError::new(
                ErrorCode::Unavailable,
                "host_shutting_down",
                "host is shutting down",
                false,
            ));
        }
        if let Some(remote) = crate::auth::active_remote_mcp() {
            let expected_id = format!("remote:{}", remote.grant_id);
            if !self.inner.remote_mcp.config().enabled
                || grant
                    .client
                    .as_ref()
                    .is_none_or(|c| c.token_id != expected_id)
            {
                return Err(SurfaceError::new(
                    ErrorCode::Unauthenticated,
                    "token_revoked",
                    "Remote MCP Connect has been disabled or revoked.",
                    false,
                ));
            }
            return Ok(Caller {
                thread_id: ThreadId::from(format!("client:{expected_id}")),
                run_id: goat2_contracts::RunId::from("client:none"),
                process_generation: 0,
                kind: ThreadKind::User,
            });
        }
        if let Some(client) = &grant.client {
            if !self.inner.client_tokens.is_active(&client.token_id) {
                return Err(SurfaceError::new(
                    ErrorCode::Unauthenticated,
                    "token_revoked",
                    "This GOAT MCP client token has been revoked or expired.",
                    false,
                ));
            }
            return Ok(Caller {
                thread_id: ThreadId::from(format!("client:{}", client.token_id)),
                run_id: goat2_contracts::RunId::from("client:none"),
                process_generation: 0,
                kind: ThreadKind::User,
            });
        }
        if grant.host_generation != self.inner.opts.host_generation {
            return Err(SurfaceError::new(
                ErrorCode::Unauthenticated,
                "stale_host_generation",
                "token from an older host start",
                false,
            ));
        }
        let stale = || {
            SurfaceError::new(
                ErrorCode::Unauthenticated,
                "stale_process_generation",
                "token from an older engine process of this thread",
                false,
            )
        };
        let mut rt = self.runtime_of(&grant.thread_id).unwrap_or_default();
        if rt.process_generation != grant.process_generation || !rt.session_alive {
            return Err(stale());
        }
        // A start in flight on an engine that reports TurnStarted: the call may have raced
        // ahead of the event, so it waits (bounded) for the turn to be bound or refused.
        if rt.active_run.is_none() && rt.start_gate.is_some() {
            self.await_start_gate(&grant.thread_id, grant.process_generation)
                .await;
            rt = self.runtime_of(&grant.thread_id).unwrap_or_default();
            if rt.process_generation != grant.process_generation || !rt.session_alive {
                return Err(stale());
            }
        }
        let Some(run_id) = rt.active_run else {
            return Err(SurfaceError::new(
                ErrorCode::FailedPrecondition,
                "no_active_run",
                "no run is active in this thread, so nothing was written",
                false,
            ));
        };
        Ok(Caller {
            thread_id: grant.thread_id.clone(),
            run_id,
            process_generation: grant.process_generation,
            kind: rt.kind.unwrap_or(ThreadKind::User),
        })
    }

    async fn is_plan_mode(&self, caller: &Caller) -> bool {
        if outside_client_for_caller(caller).is_some() {
            return false;
        }
        self.is_thread_in_plan_mode(&caller.thread_id)
    }

    async fn caller_in_plan_mode(&self, caller: &Caller) -> bool {
        if outside_client_for_caller(caller).is_some() {
            return false;
        }
        self.is_thread_in_plan_mode(&caller.thread_id)
    }

    async fn brain_fence(&self, caller: &Caller, _path: &str) -> Result<(), SurfaceResult> {
        // An outside MCP client has no bot thread; with the Pool off the gate is one atomic load.
        if caller.kind != ThreadKind::Bot || outside_client_for_caller(caller).is_some() {
            return Ok(());
        }
        crate::bot::output_allowed(self, &caller.thread_id)
            .await
            .map_err(|why| err(ErrorCode::FailedPrecondition, "brain_fenced", why))
    }

    fn brain_deadline(
        &self,
        caller: &Caller,
    ) -> Result<Option<goat2_host_ports::brain_deadline::BrainDeadline>, SurfaceResult> {
        if caller.kind != ThreadKind::Bot || outside_client_for_caller(caller).is_some() {
            return Ok(None);
        }
        // Right after brain_fence passed: the permit it confirmed (gone already: refused).
        crate::bot::pool_brain::output_permit(self, &caller.thread_id)
            .map(|permit| {
                permit.map(|p| goat2_host_ports::brain_deadline::BrainDeadline {
                    until: p.until,
                    until_wall_ms: p.until_wall_ms,
                })
            })
            .map_err(|why| {
                err(
                    ErrorCode::FailedPrecondition,
                    "brain_fenced",
                    why.to_string(),
                )
            })
    }

    async fn screen_run(
        &self,
        caller: &Caller,
        args: goat2_contracts::ScreenRunRequest,
        screen_capable: bool,
    ) -> SurfaceResult {
        // The owned task outlives a disconnected MCP caller, so it can persist an in-flight
        // effect before releasing the run fence.
        let host = self.clone();
        let caller = caller.clone();
        match tokio::spawn(
            async move { host.screen_run_owned(&caller, args, screen_capable).await },
        )
        .await
        {
            Ok(result) => result,
            Err(_) => err(
                ErrorCode::Unavailable,
                "unknown_outcome",
                "The screen cell ended unexpectedly; its effects may have landed.",
            ),
        }
    }

    async fn thread_start(&self, caller: &Caller, args: ThreadStartMcpInput) -> SurfaceResult {
        if args.interaction_mode == Some(goat2_contracts::ChildInteractionMode::Plan)
            && !self.inner.opts.plan_mode_enabled
        {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "Plan mode is not enabled",
            );
        }
        if args.mode == Some(StartMode::Wait)
            && crate::mcp::code_run::current_active_code_cell().is_some()
        {
            return err(
                ErrorCode::InvalidRequest,
                "wait_forbidden",
                "mode 'wait' is forbidden for thread.start inside an active goat_run code cell; use mode 'async' and let GOAT wake you.",
            );
        }
        if caller.kind == ThreadKind::Worker {
            return err(
                ErrorCode::PermissionDenied,
                "depth_limit",
                "a worker thread cannot start children (depth 1)",
            );
        }
        if crate::bot::registry::bot_of_thread(self, &caller.thread_id)
            .is_some_and(|b| b.archived_at.is_some())
        {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "this bot is archived; restore it before starting a thread",
            );
        }
        if args.task.trim().is_empty() {
            return err(ErrorCode::InvalidRequest, "invalid_params", "task is empty");
        }
        if args.task.len() > BLOB_THRESHOLD_BYTES {
            return err(
                ErrorCode::InvalidRequest,
                "payload_too_large",
                "task is larger than 64 KB",
            );
        }
        // The parent's `child.started` and the child's first input each carry the task as one
        // JSON log line: a task the log cannot take is refused before anything is made, where it
        // used to leave a child half made (GOAT 1 #3599, P0-03.3 orphaned children).
        let first_text = task_with_role_prefix(&args.task, args.role);
        // The key names the child in `child.started` (`by_item_id`), escaped like the task.
        let key_room = args.client_request_id.as_deref().map_or(0, |key| {
            serde_json::to_vec(key).map_or(BLOB_THRESHOLD_BYTES, |line| line.len())
        });
        if [args.task.as_str(), first_text.as_str()]
            .into_iter()
            .any(|text| {
                serde_json::to_vec(text).map_or(true, |line| {
                    line.len() + key_room + TASK_LOG_LINE_ROOM > BLOB_THRESHOLD_BYTES
                })
            })
        {
            return err(
                ErrorCode::InvalidRequest,
                "payload_too_large",
                "task is larger than 64 KB once written to the log (quotes, backslashes and control characters count twice or more)",
            );
        }
        // S1b: refuse a kind from a caller that is not a bot's thread before anything starts.
        // A continued round keeps the kind its child recorded when it was created.
        let caller_card = self.inner.store.card(&caller.thread_id);
        let bot_work_kind = match crate::core::commands::bot_work_kind_for(
            caller_card
                .as_ref()
                .is_some_and(|card| crate::core::commands::is_bot_work_caller(self, card)),
            args.bot_work_kind,
            args.isolation == Some(goat2_contracts::ThreadStartMcpIsolation::Worktree),
        ) {
            Ok(kind) => kind,
            Err(message) => return err(ErrorCode::InvalidRequest, "invalid_params", message),
        };
        if let Some(continue_from) = args.continue_from.clone() {
            return self.continue_child_round(caller, args, continue_from).await;
        }
        if let Some(machine) = args.machine.as_ref()
            && let Some(peer_host) =
                crate::mcp::remote_dispatch::resolve_target_machine(self, machine)
        {
            let target = args.target.map(|t| crate::api::TaskCreateTarget {
                host: None,
                provider_instance_id: t.provider_instance_id,
                model: t.model,
                options: t.options,
            });
            return crate::mcp::remote_dispatch::task_create(
                self,
                caller,
                crate::api::TaskCreateArgs {
                    capabilities: args.capabilities,
                    interaction_mode: args.interaction_mode,
                    task: args.task,
                    title: args.title,
                    cwd: args.cwd,
                    host: Some(peer_host),
                    model: args.model,
                    target,
                    runtime_mode: args.runtime_mode,
                    role: args.role,
                    continue_from: None,
                    isolation: args.isolation,
                    mode: args.mode,
                    timeout_ms: args.timeout_ms,
                    client_request_id: args.client_request_id,
                    machine: args.machine,
                    bot_work_kind: args.bot_work_kind,
                    attachments: args.attachments,
                },
            )
            .await;
        }
        // Every attachment is admitted before anything is made (lane AT).
        // A refusal waits until a first input must be sent: a replay of a start that already sent
        // its task answers as before even when a file has moved since.
        let mut admitted = Some(
            crate::mcp::agent_attachments::admit_for_caller(
                self,
                caller,
                args.attachments.as_deref(),
            )
            .await,
        );
        // Probe outside the run fence; resolve and validate the selection again inside it.
        if let Some(parent) = self.inner.store.card(&caller.thread_id)
            && let Ok(mode) = crate::core::child_interaction_mode(
                self.is_thread_in_plan_mode(&parent.id),
                args.interaction_mode,
                "Child task",
            )
            && let Ok(selection) = child_selection(self, &parent, &args)
        {
            let _ = crate::core::check_child_plan_support(self, &selection, &mode).await;
        }
        let fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        // A key names the child: a retry, also after a host restart, finds the same thread.
        let child_id = args.client_request_id.as_deref().map(|key| {
            ThreadId::new(format!(
                "thr_{}",
                crate::util::stable_id(&[caller.thread_id.as_str(), "thread.start", key])
            ))
        });
        if let Some(existing) = child_id.as_ref().and_then(|id| self.inner.store.card(id)) {
            if let Some(requested) = args.capabilities {
                let saved = crate::bot::capabilities::stored_spawn_ceiling(self, &existing.id)
                    .unwrap_or(goat2_contracts::bot::BotSessionCapabilities::PERSONAL_CAPABILITIES);
                if !saved.is_subset_of(requested) {
                    return err(
                        ErrorCode::Conflict,
                        "idempotency_conflict",
                        "The existing child has a wider capability ceiling than this request.",
                    );
                }
            }
            let Some(parent) = self.inner.store.card(&caller.thread_id) else {
                return internal("caller thread missing");
            };
            let parent_is_plan = self.is_thread_in_plan_mode(&parent.id);
            if parent_is_plan {
                if !crate::core::is_plan_mode_card(&existing) {
                    return crate::core::interaction_mode_escalation_denied_error("Child task");
                }
                if args.isolation == Some(goat2_contracts::ThreadStartMcpIsolation::Worktree) {
                    return crate::core::plan_mode_read_only_error("thread.start (worktree)");
                }
            }
            if let Err(e) = crate::core::child_interaction_mode(
                parent_is_plan,
                args.interaction_mode,
                "Child task",
            ) {
                return *e;
            }
            // A crash may have stopped an earlier attempt between its steps (child created,
            // workspace bound, parent `child.started`, child's first input). Finish the missing
            // ones before answering, so a retry never reports a start that did not happen.
            //
            // A child slot of this parent is held while deciding: the orphan watchdog leaves a
            // child alone while its parent has a start in flight, so it cannot settle this child
            // between the reads below and the first input (P0-03.3). A full budget only refuses
            // when the input still has to be sent.
            let held = self.reserve_child(&caller.thread_id);
            let parent_log = match self.whole_log(&caller.thread_id).await {
                Ok(lines) => lines,
                Err(e) => return *e,
            };
            #[cfg(test)]
            super::commands::pause_test_memory(&format!("thread-start-replay:{}", existing.id))
                .await;
            let recorded = parent_log.iter().any(|l| {
                matches!(&l.event, LogEvent::ChildStarted(c) if c.child_thread_id == existing.id)
            });
            let start_key = format!("mcp:{}:start", existing.id);
            let input = match self.input_with_key(&existing.id, &start_key).await {
                Ok(input) => input,
                Err(e) => return *e,
            };
            // A child that never got its task and was settled `not_started` (by the parent's
            // report, or by its own failed preparation with no input ever accepted: the orphan
            // watchdog, a restart) is dead: the replay answers that and sends nothing into it
            // (GOAT 1 records the failed attempt, `Orchestrator.ts:9160-9253`).
            if input.is_none()
                && let Some(answer) = settled_not_started(self, &parent_log, &existing.id)
            {
                return SurfaceResult::ok(json!({
                    "started": started_json(&existing, None),
                    "deduplicated": true,
                    "released": "completed",
                    "result": outcome_json(&answer),
                }));
            }
            // A bot's child that still has to get its task takes a lane of the bot's work ledger
            // first (GOAT2_BOT_WATCHDOG), unless it holds one: a replay never bypasses it.
            let mut lane = if input.is_none() {
                match crate::bot::work_ledger::admit_replayed_child(
                    self,
                    &caller.thread_id,
                    &existing,
                    &args.task,
                    args.client_request_id.as_deref(),
                ) {
                    Ok(lane) => lane,
                    Err(answer) => return *answer,
                }
            } else {
                None
            };
            // A child slot is held before anything is written: a full budget refuses the retry
            // with nothing registered, never a registered child with no task.
            let reservation = if input.is_none() {
                let Some(reservation) = held else {
                    if let Some(lane) = lane {
                        lane.failed();
                    }
                    return SurfaceResult::err(
                        ErrorCode::ResourceExhausted,
                        "child_budget",
                        self.child_budget_message(),
                        true,
                    );
                };
                Some(reservation)
            } else {
                drop(held);
                None
            };
            let mut completed = Vec::new();
            if args.isolation == Some(goat2_contracts::ThreadStartMcpIsolation::Worktree)
                && existing.workspace.is_none()
            {
                let parent_card = self.inner.store.card(&caller.thread_id);
                let strategy = child_worktree_strategy(parent_card.as_ref());
                if let Err(e) = crate::worktree::wiring::record_workspace(self, &existing, strategy)
                {
                    if let Some(lane) = lane {
                        lane.failed();
                    }
                    return internal(e);
                }
            }
            if !recorded {
                let by_item_id = existing
                    .parent
                    .as_ref()
                    .map(|p| p.by_item_id.clone())
                    .unwrap_or_else(|| ItemId::new(format!("mcp:{}:thread.start", caller.run_id)));
                if let Err(e) = self.append(
                    &caller.thread_id,
                    vec![LogEvent::ChildStarted(ChildStarted {
                        child_thread_id: existing.id.clone(),
                        task: args.task.clone(),
                        by_item_id,
                    })],
                ) {
                    if let Some(lane) = lane {
                        lane.failed();
                    }
                    return internal(e);
                }
                completed.push("child.started");
            }
            if input.is_none() {
                let _reservation = reservation;
                let first = NewInput {
                    context_records: Vec::new(),
                    caller_run: None,
                    from: InputSource::System,
                    created_by: Some(goat2_contracts::Actor::Agent),
                    sender_thread_id: Some(caller.thread_id.clone()),
                    creation_source: Some(goat2_contracts::CreationSource::Mcp),
                    kind: None,
                    source: None,
                    request_hash: None,
                    target_boundary: None,
                    text: task_with_role_prefix(&args.task, args.role),
                    attachments: Vec::new(),
                    mode: None,
                    client_request_id: start_key,
                    model_override: None,
                };
                if let Some(lane) = lane.as_mut() {
                    lane.sending();
                }
                let files = match admitted.take() {
                    Some(Ok(files)) => files,
                    Some(Err(refusal)) => {
                        if let Some(lane) = lane {
                            lane.failed();
                        }
                        return refusal;
                    }
                    None => Vec::new(),
                };
                let attachments =
                    match upload_start_attachments(self, caller, &existing.id, files).await {
                        Ok(attachments) => attachments,
                        Err(refusal) => {
                            if let Some(lane) = lane {
                                lane.failed();
                            }
                            return refusal;
                        }
                    };
                match crate::mcp::agent_attachments::deliver(
                    self,
                    &existing.id,
                    first,
                    attachments,
                    crate::mcp::agent_attachments::Delivery::Input,
                )
                .await
                {
                    Ok(_) => {}
                    Err(crate::mcp::agent_attachments::DeliverError::Surface(refusal)) => {
                        if let Some(lane) = lane {
                            lane.failed();
                        }
                        return refusal;
                    }
                    Err(crate::mcp::agent_attachments::DeliverError::Refused(r)) => {
                        record_child_not_started(self, &caller.thread_id, &existing, &r.message);
                        if let Some(lane) = lane {
                            lane.failed();
                        }
                        return internal(r.message);
                    }
                }
                if let Some(lane) = lane {
                    lane.started();
                }
                completed.push("first input");
            }
            // The child's own engine, as a new start reports it (C5-41 started metadata).
            let started = started_json(&existing, None);
            if args.mode != Some(StartMode::Wait) {
                return SurfaceResult::ok(json!({
                    "started": started,
                    "deduplicated": true,
                    "completedSteps": completed,
                }));
            }
            // A wait-mode retry keeps wait-mode semantics: this run owns the child (Stop
            // cascades to it) and the call waits for its result like the first attempt.
            self.record_wait_mode(&caller.run_id, &existing.id);
            drop(fenced);
            // Clamped like a new start's wait (C5-41).
            let waited = self
                .wait_child(
                    caller,
                    &existing.id,
                    args.timeout_ms.map(|ms| ms.min(60_000)),
                )
                .await;
            return match waited {
                SurfaceResult::Ok { value, meta, .. } => SurfaceResult::Ok {
                    value: json!({
                        "started": started,
                        "deduplicated": true,
                        "completedSteps": completed,
                        "wait": value,
                    }),
                    meta,
                    images: Vec::new(),
                },
                other => other,
            };
        }
        // Held until the child's first input made it busy, so parallel starts cannot pass the cap.
        let Some(parent_card) = self.inner.store.card(&caller.thread_id) else {
            return internal("caller thread missing");
        };
        let parent_is_plan = self.is_thread_in_plan_mode(&parent_card.id);
        // A new child: an attachment that cannot be sent refuses the start before it is made.
        if let Some(Err(refusal)) = admitted.take_if(|a| a.is_err()) {
            return refusal;
        }
        let child_interaction_mode = match crate::core::child_interaction_mode(
            parent_is_plan,
            args.interaction_mode,
            "Child task",
        ) {
            Ok(mode) => mode,
            Err(e) => return *e,
        };
        if parent_is_plan
            && args.isolation == Some(goat2_contracts::ThreadStartMcpIsolation::Worktree)
        {
            return crate::core::plan_mode_read_only_error("thread.start (worktree)");
        }
        let selection = match child_selection(self, &parent_card, &args) {
            Ok(selection) => selection,
            Err(e) => return *e,
        };
        // v1 task.create runtimeMode: a child never runs above this thread (an unknown mode on
        // either side counts as above). v1 resolveRuntimeMode, OrchestratorMcpService.ts:409-440.
        if let Some(mode) = &args.runtime_mode
            && crate::bot::routing::exceeds(&parent_card.engine.runtime_mode, mode)
        {
            return err(
                ErrorCode::PermissionDenied,
                "runtime_mode_escalation_denied",
                format!(
                    "Child runtime mode {} is broader than parent mode {}.",
                    mode.as_str(),
                    parent_card.engine.runtime_mode.as_str()
                ),
            );
        }
        if let Err(error) =
            crate::core::check_child_plan_support_now(self, &selection, &child_interaction_mode)
        {
            return *error;
        }
        let title = args
            .title
            .clone()
            .unwrap_or_else(|| clamp_chars(args.task.lines().next().unwrap_or("Task").trim(), 80));
        // A bot's own delegation (GOAT2_BOT_WATCHDOG, on by default): its work ledger decides first
        // (maxLanes FIFO, STOPPED_AGAIN, JOINED_NOTE, fan-out pause). The lane is freed on any
        // return before the child accepted its task.
        let mut lane = match crate::bot::work_ledger::admit_child_start(
            self,
            &caller.thread_id,
            &title,
            &args.task,
            args.client_request_id.as_deref(),
        ) {
            Ok(lane) => lane,
            Err(answer) => return *answer,
        };
        let Some(reservation) = self.reserve_child(&caller.thread_id) else {
            return SurfaceResult::err(
                ErrorCode::ResourceExhausted,
                "child_budget",
                format!(
                    "this thread already runs {} children; wait for one to finish",
                    self.inner.opts.max_children
                ),
                true,
            );
        };
        let Some(parent) = self.inner.store.card(&caller.thread_id) else {
            return internal("caller thread missing");
        };
        let by_item_id = ItemId::new(format!(
            "mcp:{}:thread.start:{}",
            caller.run_id,
            args.client_request_id
                .clone()
                .unwrap_or_else(|| new_id("call"))
        ));
        let child_cwd = match args.cwd.clone() {
            Some(explicit) => explicit,
            None => match crate::worktree::wiring::resolve_thread_cwd(&parent).await {
                Ok(cwd) => cwd,
                Err(e) => {
                    return err(ErrorCode::Unavailable, "worktree_missing", e.to_string());
                }
            },
        };
        let child_root = std::path::PathBuf::from(&child_cwd);
        // An explicit cwd files the child under the project that holds it (MCP-T3 S6).
        let child_project =
            match crate::mcp::remote_dispatch::place_project(self, None, args.cwd.as_deref()) {
                Ok(None) if args.cwd.is_none() => parent.project_id.clone(),
                Ok(placed) => placed,
                Err(refused) => return *refused,
            };
        let child_strategy = (args.isolation
            == Some(goat2_contracts::ThreadStartMcpIsolation::Worktree))
        .then(|| (child_root.as_path(), child_worktree_strategy(Some(&parent))));
        let capability_fence = self.inner.memory.send_fence_read().await;
        let child = match crate::core::commands::create_thread_with_workspace_and_capabilities(
            self,
            child_id,
            NewThread {
                project_id: child_project,
                kind: ThreadKind::Worker,
                side_chat_of: None,
                title,
                bot_id: parent.bot_id.clone(),
                parent: Some(ParentRef {
                    thread_id: caller.thread_id.clone(),
                    by_item_id: by_item_id.clone(),
                }),
                launched_by: None,
                engine: EngineConfig {
                    interaction_mode: Some(child_interaction_mode),
                    provider_instance_id: selection.instance_id.clone(),
                    model_selection: selection,
                    runtime_mode: crate::core::commands::start_runtime_mode(
                        args.runtime_mode.clone(),
                        Some(&parent.engine.runtime_mode),
                    ),
                    cwd: child_cwd,
                },
                bot_work_kind,
            },
            child_strategy,
            args.capabilities,
        ) {
            Ok(card) => card,
            Err(e) => return internal(e),
        };
        drop(capability_fence);
        if let Some(lane) = lane.as_mut() {
            lane.bind(&child.id);
        }
        if let Err(e) = self.append(
            &caller.thread_id,
            vec![LogEvent::ChildStarted(ChildStarted {
                child_thread_id: child.id.clone(),
                task: args.task.clone(),
                by_item_id,
            })],
        ) {
            if let Some(lane) = lane {
                lane.failed();
            }
            return internal(e);
        }
        if self
            .inner
            .scheduled_tasks
            .is_scheduled_task_origin(self, &caller.thread_id, &caller.run_id)
            .await
            .unwrap_or(false)
        {
            self.inner
                .scheduled_tasks
                .mark_scheduled_descendant(child.id.clone());
        }
        let wait = args.mode == Some(StartMode::Wait);
        // Register the waiter before the child can finish; the run owns this child as a
        // wait-mode child until it ends, even if the wait times out.
        let rx = wait.then(|| {
            self.record_wait_mode(&caller.run_id, &child.id);
            let (guard, promotion) = self.register_inflight_wait(
                &caller.thread_id,
                &caller.run_id,
                super::wait_promotion::InflightWaitKind::StartWait,
                Some(&child.id),
            );
            (
                self.add_waiter_with_detached(
                    &child.id,
                    &caller.thread_id,
                    caller.run_id.clone(),
                    guard.detached_flag(),
                    false,
                ),
                guard,
                promotion,
            )
        });
        let input = NewInput {
            context_records: Vec::new(),
            caller_run: None,
            from: InputSource::System,
            created_by: Some(goat2_contracts::Actor::Agent),
            sender_thread_id: Some(caller.thread_id.clone()),
            creation_source: Some(goat2_contracts::CreationSource::Mcp),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            text: task_with_role_prefix(&args.task, args.role),
            attachments: Vec::new(),
            mode: None,
            client_request_id: format!("mcp:{}:start", child.id),
            model_override: None,
        };
        // Never fires for a child made above: bot_of_thread matches a bot's session thread
        // (bot/registry.rs), and a new Worker child is none. Kept as is (coordinator).
        if crate::bot::registry::bot_of_thread(self, &child.id)
            .is_some_and(|b| b.archived_at.is_some())
        {
            if let Some(lane) = lane {
                lane.failed();
            }
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "this bot is archived; restore it before sending messages",
            );
        }
        if let Some(lane) = lane.as_mut() {
            lane.sending();
        }
        let attachments = match upload_start_attachments(
            self,
            caller,
            &child.id,
            match admitted.take() {
                Some(Ok(files)) => files,
                _ => Vec::new(),
            },
        )
        .await
        {
            Ok(attachments) => attachments,
            Err(refusal) => {
                // Left unstarted: a retry with the same key replays the start and sends again.
                if let Some(lane) = lane {
                    lane.failed();
                }
                return refusal;
            }
        };
        match crate::mcp::agent_attachments::deliver(
            self,
            &child.id,
            input,
            attachments,
            crate::mcp::agent_attachments::Delivery::Input,
        )
        .await
        {
            Ok(_) => {}
            Err(crate::mcp::agent_attachments::DeliverError::Surface(refusal)) => {
                // Left unstarted: a retry with the same key replays the start and sends again.
                if let Some(lane) = lane {
                    lane.failed();
                }
                return refusal;
            }
            Err(crate::mcp::agent_attachments::DeliverError::Refused(r)) => {
                record_child_not_started(self, &caller.thread_id, &child, &r.message);
                if let Some(lane) = lane {
                    lane.failed();
                }
                return internal(r.message);
            }
        }
        if let Some(lane) = lane {
            lane.started();
        }
        drop(reservation);
        drop(fenced);
        let started = started_json(
            &child,
            Some(if wait {
                StartMode::Wait
            } else {
                StartMode::Async
            }),
        );
        let Some((rx, _guard, promotion)) = rx else {
            return SurfaceResult::ok(json!({
                "started": started,
                "next": "The child's result wakes this thread when it finishes; do not poll.",
            }));
        };
        let max = self.inner.opts.max_wait;
        // C5-41: a wait above 60000 ms is clamped, never refused.
        let timeout = args
            .timeout_ms
            .map_or(max, |ms| Duration::from_millis(ms.min(60_000)).min(max));
        let mut result = self
            .wait_started_child(caller, &child.id, timeout, rx, promotion)
            .await;
        if let SurfaceResult::Ok { value, .. } = &mut result {
            value["started"] = started;
        }
        result
    }

    async fn thread_send(&self, caller: &Caller, mut args: ThreadSendArgs) -> SurfaceResult {
        // waitForReply (lane goat2_mcp_reply_delivery S1): send without it, so the fence and any
        // child reservation end with the send, then wait for the reply to that input.
        if args.wait_for_reply == Some(true) {
            args.wait_for_reply = None;
            let (host, timeout_ms) = (args.host.clone(), args.wait_timeout_ms.take());
            let sent = Box::pin(self.thread_send(caller, args)).await;
            return self.attach_reply(caller, host, timeout_ms, sent).await;
        }
        if args.wait_timeout_ms.is_some() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "waitTimeoutMs needs waitForReply: true",
            );
        }
        let remote_host =
            match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
                Ok(h) => h,
                Err(e) => return e,
            };
        if let Some(peer_host) = remote_host {
            if outside_client_for_caller(caller).is_none() {
                if self.is_thread_in_plan_mode(&caller.thread_id)
                    && caller.kind == ThreadKind::Worker
                {
                    return err(
                        ErrorCode::PermissionDenied,
                        "read_only_worker_parent_only",
                        "A worker in Plan mode may only message its direct parent.",
                    );
                }
                if crate::bot::capabilities::effective_thread_capabilities(self, &caller.thread_id)
                    != goat2_contracts::bot::BotSessionCapabilities::PERSONAL_CAPABILITIES
                {
                    return err(
                        ErrorCode::PermissionDenied,
                        "cross_context_capability_denied",
                        "A restricted context cannot verify a remote recipient's capability ceiling.",
                    );
                }
            }
            // Attachments (lane AT): the files are this machine's, admitted against this thread's
            // boundary; the peer gets their bytes on the stream that carries the message.
            let requested = args.attachments.as_ref().is_some_and(|a| !a.is_empty());
            let admitted = if requested {
                Some(
                    crate::mcp::agent_attachments::admit_for_caller(
                        self,
                        caller,
                        args.attachments.as_deref(),
                    )
                    .await,
                )
            } else {
                None
            };
            let _attachment_guard = match (requested, &args.client_request_id) {
                (true, Some(key)) => match crate::mcp::agent_attachments::guard(
                    self,
                    &format!("send:{}:{peer_host}:{key}", caller.thread_id),
                ) {
                    Ok(guard) => Some(guard),
                    Err(refusal) => return refusal,
                },
                _ => None,
            };
            return crate::mcp::remote_dispatch::thread_send_remote(
                self, caller, &peer_host, args, admitted,
            )
            .await;
        }
        let child = match self.readable_local_thread(&args.thread_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        let outside_client = outside_client_for_caller(caller);
        let verified_reply_to = if let Some(ref peer_id) = args.reply_to {
            let Some(ref client) = outside_client else {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "replyTo is only supported for outside MCP clients",
                );
            };
            match self
                .inner
                .external_mailboxes
                .verify_peer_for_token_async(
                    client.token_id.clone(),
                    peer_id.clone(),
                    crate::core::external_mailbox::now_unix_ms(),
                )
                .await
            {
                Ok(meta) => Some(meta),
                Err(e) => {
                    return SurfaceResult::Error {
                        error: e.into_surface_error(),
                    };
                }
            }
        } else {
            None
        };
        if outside_client.is_none() {
            let Some(sender) = self.inner.store.card(&caller.thread_id) else {
                return err(
                    ErrorCode::NotFound,
                    "thread_not_found",
                    "calling thread not found",
                );
            };
            // Only a run directly started by a local person counts as interactive.
            let interactive = matches!(sender.kind, ThreadKind::User | ThreadKind::Bot)
                && self
                    .inner
                    .store
                    .read_after(&sender.id, 0)
                    .ok()
                    .is_some_and(|lines| {
                        let ids = lines.iter().find_map(|line| match &line.event {
                            LogEvent::RunStarted(start) if start.run_id == caller.run_id => {
                                Some(&start.input_ids)
                            }
                            _ => None,
                        });
                        ids.is_some_and(|ids| {
                            !ids.is_empty()
                                && ids.iter().all(|id| {
                                    lines.iter().any(|line| match &line.event {
                                        LogEvent::InputAccepted(input) => {
                                            id == &input.input_id
                                                && matches!(input.from, InputSource::User)
                                                && !matches!(
                                                    input.created_by,
                                                    Some(
                                                        goat2_contracts::Actor::Agent
                                                            | goat2_contracts::Actor::System
                                                    )
                                                )
                                                && !matches!(
                                            input.creation_source,
                                            Some(
                                                goat2_contracts::CreationSource::Mcp
                                                    | goat2_contracts::CreationSource::Server
                                            )
                                        )
                                        }
                                        _ => false,
                                    })
                                })
                        })
                    })
                && !self
                    .inner
                    .scheduled_tasks
                    .is_scheduled_task_origin(self, &sender.id, &caller.run_id)
                    .await
                    .unwrap_or(true);
            let sender_caps =
                crate::bot::capabilities::effective_thread_capabilities(self, &sender.id);
            let recipient_caps =
                crate::bot::capabilities::effective_thread_capabilities(self, &child.id);
            let sender_bot = super::actor::resolve_owning_bot(self, &sender);
            let recipient_bot = super::actor::resolve_owning_bot(self, &child);
            let verdict = crate::bot::capabilities::evaluate_message_escalation(
                &sender,
                &child,
                &caller.run_id,
                &args.text,
                sender_caps,
                recipient_caps,
                sender_bot.as_ref().and_then(|b| b.tools.as_ref()),
                recipient_bot.as_ref().and_then(|b| b.tools.as_ref()),
                self.supplied_card_in_plan_mode(&sender),
                interactive,
            );
            match verdict {
                crate::bot::capabilities::EscalationVerdict::Allow => {}
                crate::bot::capabilities::EscalationVerdict::HardBlock { reason, message } => {
                    if reason != "cross_context_capability_denied"
                        || !crate::bot::routing::exceeds(
                            &sender.engine.runtime_mode,
                            &child.engine.runtime_mode,
                        )
                    {
                        return err(ErrorCode::PermissionDenied, reason, message);
                    }
                }
                crate::bot::capabilities::EscalationVerdict::NeedsHumanApproval(request) => {
                    // The approval carries the text only: files are never dropped silently.
                    if args.attachments.as_ref().is_some_and(|a| !a.is_empty()) {
                        return err(
                            ErrorCode::PermissionDenied,
                            "approval_needed",
                            "This message needs the person's approval, which cannot carry attachments; send it without them",
                        );
                    }
                    if !sender_caps.chats {
                        return err(
                            ErrorCode::PermissionDenied,
                            "capability_denied",
                            "This thread cannot send chats.",
                        );
                    }
                    if args.text.len() > BLOB_THRESHOLD_BYTES {
                        return err(
                            ErrorCode::InvalidRequest,
                            "payload_too_large",
                            "text is larger than 64 KB",
                        );
                    }
                    let _approval_lock = crate::bot::escalation::transaction().await;
                    let _fenced = match self.fence(caller).await {
                        Ok(guard) => guard,
                        Err(error) => return *error,
                    };
                    let _policy_fence = self.inner.memory.send_fence_read().await;
                    if !crate::bot::capabilities::effective_thread_capabilities(self, &sender.id)
                        .chats
                    {
                        return err(
                            ErrorCode::PermissionDenied,
                            "capability_denied",
                            "This thread cannot send chats.",
                        );
                    }
                    return match crate::bot::escalation::open(
                        self,
                        caller,
                        &child.id,
                        &args.text,
                        args.mode.clone(),
                        request.escalated_axes,
                        request.approval_digest,
                    ) {
                        Ok(result) => result,
                        Err(message) => err(
                            ErrorCode::PermissionDenied,
                            "escalation_approval_unavailable",
                            message,
                        ),
                    };
                }
            }
            let direct_parent = sender.kind == ThreadKind::Worker
                && sender
                    .parent
                    .as_ref()
                    .is_some_and(|parent| parent.thread_id == child.id);
            if !sender_caps.chats
                && !direct_parent
                && !crate::bot::routing::exceeds(
                    &sender.engine.runtime_mode,
                    &child.engine.runtime_mode,
                )
            {
                return err(
                    ErrorCode::PermissionDenied,
                    "capability_denied",
                    "This thread cannot send chats.",
                );
            }
        }
        #[cfg(test)]
        super::commands::pause_test_memory(&format!("send-capability-pause:{}", caller.thread_id))
            .await;
        // Any thread on this host takes a message from a thread whose runtime mode covers its own
        // (GOAT 1 OrchestratorMcpService.ts:3428-3433, docs/lanes/MCP-T3.md section 1); the parent
        // path (child budget, child round, scheduled mark) stays for the caller's own children.
        let foreign =
            outside_client.is_none() && !self.is_owned_child_or_launch(&caller.thread_id, &child);
        if foreign && child.id == caller.thread_id {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "a thread cannot send to itself",
            );
        }
        let escalated = |card: &ThreadCard| {
            let client = outside_client.as_ref()?;
            let mode = &card.engine.runtime_mode;
            (client.runtime_mode_ceiling())
                .is_none_or(|c| crate::bot::routing::exceeds(&c, mode))
                .then(|| {
                    err(
                        ErrorCode::PermissionDenied,
                        "runtime_mode_escalation_denied",
                        format!(
                            "Thread {} runs in {} mode, above this client token's {} mode.",
                            card.id,
                            mode.as_str(),
                            client.mode.as_str()
                        ),
                    )
                })
        };
        if let Some(refused) = escalated(&child) {
            return refused;
        }
        if crate::bot::registry::bot_of_thread(self, &child.id)
            .is_some_and(|b| b.archived_at.is_some())
        {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "this bot is archived; restore it before sending messages",
            );
        }
        if args.text.len() > BLOB_THRESHOLD_BYTES {
            return err(
                ErrorCode::InvalidRequest,
                "payload_too_large",
                "text is larger than 64 KB",
            );
        }
        // Attachments (lane AT): every path admitted before anything moves; one call per key at a
        // time, so the keyed lookup below runs under the guard (design "Order and retry contract").
        // A refusal is answered only after the keyed lookup: a retry whose first call went through
        // gets that answer even when a file has moved since.
        let requested = args.attachments.as_ref().is_some_and(|a| !a.is_empty());
        let admitted = crate::mcp::agent_attachments::admit_for_caller(
            self,
            caller,
            args.attachments.as_deref(),
        )
        .await;
        let _attachment_guard = match (requested, &args.client_request_id) {
            (true, Some(key)) => match crate::mcp::agent_attachments::guard(
                self,
                &format!("send:{}:{key}", caller.thread_id),
            ) {
                Ok(guard) => Some(guard),
                Err(refusal) => return refusal,
            },
            _ => None,
        };
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        if outside_client.is_some() {
            let fresh_child = match self.own_child_or_launch(caller, &args.thread_id) {
                Ok(c) => c,
                Err(e) => return *e,
            };
            if let Some(refused) = escalated(&fresh_child) {
                return refused;
            }
        }
        // Keyed per (parent thread, key): a retry after a lost reply or a host restart finds the
        // input it already made.
        let key = args
            .client_request_id
            .as_deref()
            .map(|k| format!("mcp:{}:send:{k}", caller.thread_id));
        let found = match &key {
            Some(key) => match self.input_with_key(&child.id, key).await {
                Ok(found) => found,
                Err(e) => return *e,
            },
            None => None,
        };
        if let Some(input_id) = found {
            let mut value = json!({
                "threadId": child.id,
                "inputId": input_id,
                "messageId": input_id,
                "deduplicated": true,
            });
            self.add_baseline(&mut value, &child.id, &input_id, 0).await;
            // S3: a retry (after a lost answer or a restart that dropped the watch) watches the
            // message if nothing does, and says where its reply stands.
            if outside_client.is_some() {
                let state = self.inbox_state(caller, &child.id, &input_id, &value);
                value["inbox"] = json!(state);
                if let Some(ref meta) = verified_reply_to {
                    let _ = self
                        .inner
                        .external_mailboxes
                        .grant_reply_async(
                            child.id.as_str().to_owned(),
                            meta.peer_id.clone(),
                            crate::core::external_mailbox::now_unix_ms(),
                        )
                        .await;
                    value["replyTo"] = json!(meta.peer_id);
                    if let Some(after) = value["baselineSeq"].as_u64() {
                        self.watch_for_external_mailbox(
                            meta.peer_id.clone(),
                            child.id.clone(),
                            input_id.clone(),
                            after,
                        );
                    }
                }
            }
            return SurfaceResult::ok(value);
        }
        let child_busy = self.runtime_of(&child.id).is_some_and(|rt| rt.busy);
        // GOAT 1 checks the target's runtime mode on every send, a parent's to its own child
        // included (OrchestratorMcpService.ts:3457, resolveRuntimeMode :410-421 @9a305e95e5b): a
        // thread never messages a thread whose mode is broader than its own. Checked on the current
        // card before anything below registers a child round; the target's actor checks it again
        // under its own lock, against the card and the mode its running turn started with.
        let caller_ceiling = if outside_client.is_some() {
            None
        } else {
            let Some(mine) = self.inner.store.card(&caller.thread_id) else {
                return err(
                    ErrorCode::NotFound,
                    "thread_not_found",
                    "calling thread not found",
                );
            };
            let ceiling = mine.engine.runtime_mode;
            let current = self
                .inner
                .store
                .card(&child.id)
                .unwrap_or_else(|| child.clone());
            if crate::bot::routing::exceeds(&ceiling, &current.engine.runtime_mode) {
                return err(
                    ErrorCode::PermissionDenied,
                    "runtime_mode_escalation_denied",
                    format!(
                        "Thread {} runs in {} mode, above this thread's {} mode.",
                        current.id,
                        current.engine.runtime_mode.as_str(),
                        ceiling.as_str()
                    ),
                );
            }
            // An agent's send never reaches an archived thread, its own child included (GOAT 1
            // ThreadManagementService.ts:1326-1327 @9a305e95e5b); refused here too, before a child
            // round is registered.
            if current.archived_at.is_some() {
                return thread_send_refusal(crate::core::actor::Refusal::new(
                    crate::api::Reason::NotAllowed,
                    "the thread is archived",
                ));
            }
            Some(ceiling)
        };
        let attachments = if !requested {
            Vec::new()
        } else {
            let admitted = match admitted {
                Ok(admitted) => admitted,
                Err(refusal) => return refusal,
            };
            let scope = format!(
                "agent:{}:send:{}:{}",
                caller.thread_id,
                child.id,
                args.client_request_id
                    .clone()
                    .unwrap_or_else(|| new_id("call"))
            );
            match crate::mcp::agent_attachments::upload_into(
                self,
                Some(&child.id),
                admitted,
                &scope,
            )
            .await
            {
                Ok(attachments) => attachments,
                Err(refusal) => return refusal,
            }
        };
        let _reservation = if child_busy || outside_client.is_some() || foreign {
            None
        } else {
            match self.reserve_child(&caller.thread_id) {
                Some(r) => Some(r),
                None => {
                    return SurfaceResult::err(
                        ErrorCode::ResourceExhausted,
                        "child_budget",
                        self.child_budget_message(),
                        true,
                    );
                }
            }
        };
        // Register a new round before admitting its input; a retry sees the parent's folded
        // registration if a crash interrupts admission.
        if !child_busy
            && let Some(parent) = &child.parent
            && parent.thread_id == caller.thread_id
        {
            let _registration = self
                .inner
                .child_registrations
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some(parent_fold) = self.inner.store.fold(&parent.thread_id)
                && !parent_fold.running_child_ids.contains(&child.id)
            {
                let child_fold = self.inner.store.fold(&child.id);
                let accepted_inputs_before = child_fold.as_ref().map(|fold| fold.counters.inputs);
                if child_fold.is_some_and(|fold| fold.report.is_some())
                    && let Err(e) = self.append(
                        &child.id,
                        vec![LogEvent::ThreadChanged(Box::new(
                            goat2_contracts::ThreadChanged {
                                report: Some(None),
                                ..Default::default()
                            },
                        ))],
                    )
                {
                    return internal(e);
                }
                let by_item_id = ItemId::new(format!(
                    "mcp:{}:thread.send:{}:{}",
                    caller.run_id,
                    child.id,
                    args.client_request_id
                        .clone()
                        .unwrap_or_else(|| new_id("call"))
                ));
                if let Err(e) = self.append(
                    &parent.thread_id,
                    vec![
                        LogEvent::ThreadChanged(Box::new(goat2_contracts::ThreadChanged {
                            child_registration: Some(goat2_contracts::ChildRegistration {
                                child_thread_id: child.id.clone(),
                                accepted_inputs_before,
                            }),
                            ..Default::default()
                        })),
                        LogEvent::ChildStarted(ChildStarted {
                            child_thread_id: child.id.clone(),
                            task: args.text.clone(),
                            by_item_id,
                        }),
                    ],
                ) {
                    return internal(e);
                }
            }
        }
        if outside_client.is_none()
            && !foreign
            && self
                .inner
                .scheduled_tasks
                .is_scheduled_task_origin(self, &caller.thread_id, &caller.run_id)
                .await
                .unwrap_or(false)
        {
            self.inner
                .scheduled_tasks
                .mark_scheduled_descendant(child.id.clone());
        }
        let admitted_text = if let Some(ref meta) = verified_reply_to {
            let banner = crate::core::external_mailbox::format_external_provenance(
                &meta.peer_id,
                &meta.label,
            );
            format!("{banner}\n{}", args.text)
        } else {
            args.text
        };
        let input = NewInput {
            context_records: Vec::new(),
            caller_run: None,
            from: InputSource::System,
            created_by: Some(goat2_contracts::Actor::Agent),
            sender_thread_id: if outside_client.is_some() {
                None
            } else {
                Some(caller.thread_id.clone())
            },
            creation_source: Some(goat2_contracts::CreationSource::Mcp),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            text: admitted_text,
            attachments: Vec::new(),
            // MCP and agent-to-agent messages always steer into an active turn unless
            // interrupting; unknown modes remain untouched so validation rejects them.
            mode: crate::core::actor::agent_send_mode(args.mode),
            client_request_id: key
                .unwrap_or_else(|| format!("mcp:{}:send:{}", caller.thread_id, new_id("call"))),
            model_override: None,
        };
        // Every sender carries a ceiling the target actor checks under its own lock: a thread its
        // own runtime mode, an outside client its token's (none for a read-only token).
        let ceiling = match caller_ceiling {
            Some(ceiling) => ceiling,
            None => {
                let Some(ceiling) = outside_client
                    .as_ref()
                    .and_then(|client| client.runtime_mode_ceiling())
                else {
                    return SurfaceResult::err(
                        ErrorCode::PermissionDenied,
                        "capability_denied",
                        "This tool changes the environment, and this MCP client was approved for read-only access.",
                        false,
                    );
                };
                ceiling
            }
        };
        // Where to look for this input's line afterwards (`baselineSeq`).
        let before_send = self
            .inner
            .store
            .card(&child.id)
            .map_or(0, |c| c.applied_seq);
        let admit = match crate::mcp::agent_attachments::deliver(
            self,
            &child.id,
            input,
            attachments,
            crate::mcp::agent_attachments::Delivery::InputWithCeiling(ceiling),
        )
        .await
        {
            Ok(ack) => Ok(ack),
            Err(crate::mcp::agent_attachments::DeliverError::Refused(refusal)) => Err(refusal),
            Err(crate::mcp::agent_attachments::DeliverError::Surface(refusal)) => return refusal,
        };
        match admit {
            Ok(InputAck { input_id, run_id }) => {
                let mut value = json!({
                    "threadId": child.id,
                    "inputId": input_id,
                    "messageId": input_id,
                    "steeredInto": run_id,
                    "runId": run_id,
                });
                self.add_baseline(&mut value, &child.id, &input_id, before_send)
                    .await;
                // S3: an outside client's message gets its reply filed in that client's inbox.
                if outside_client.is_some() {
                    let state = self.inbox_state(caller, &child.id, &input_id, &value);
                    value["inbox"] = json!(state);
                    if let Some(ref meta) = verified_reply_to {
                        let _ = self
                            .inner
                            .external_mailboxes
                            .grant_reply_async(
                                child.id.as_str().to_owned(),
                                meta.peer_id.clone(),
                                crate::core::external_mailbox::now_unix_ms(),
                            )
                            .await;
                        value["replyTo"] = json!(meta.peer_id);
                        if let Some(after) = value["baselineSeq"].as_u64() {
                            self.watch_for_external_mailbox(
                                meta.peer_id.clone(),
                                child.id.clone(),
                                input_id.clone(),
                                after,
                            );
                        }
                    }
                }
                SurfaceResult::ok(value)
            }
            Err(r) if r.code == crate::api::Reason::RuntimeModeEscalationDenied => {
                SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "runtime_mode_escalation_denied",
                    r.message,
                    false,
                )
            }
            Err(r) if r.code == crate::api::Reason::InteractionModeEscalationDenied => {
                SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "interaction_mode_escalation_denied",
                    r.message,
                    false,
                )
            }
            Err(r)
                if matches!(
                    r.code,
                    crate::api::Reason::CrossContextCapabilityDenied
                        | crate::api::Reason::ReadOnlyWorkerParentOnly
                        | crate::api::Reason::CapabilityDenied
                ) =>
            {
                SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    r.code.as_str(),
                    r.message,
                    false,
                )
            }
            Err(r) => thread_send_refusal(r),
        }
    }

    async fn thread_replies_read(&self, caller: &Caller, thread_id: ThreadId) -> SurfaceResult {
        if let Some(denied) = history_denial(self, caller, &thread_id) {
            return denied.into();
        }
        // thread.read's authorization: any thread of this machine (readable_local_thread); the MCP
        // edge checks a client token's scope.
        let card = match self.readable_local_thread(&thread_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        let lines = match self.log_after(&card.id, 0).await {
            Ok(lines) => lines,
            Err(e) => return *e,
        };
        let running = self
            .inner
            .store
            .card_and_fold(&card.id)
            .is_some_and(|(_, fold)| fold.active_run_id.is_some());
        match serde_json::to_value(crate::api::replies_snapshot(&card.id, &lines, running)) {
            Ok(value) => SurfaceResult::ok(value),
            Err(e) => internal(e),
        }
    }

    fn thread_replies_watch(
        &self,
        caller: &Caller,
        thread_id: &ThreadId,
    ) -> Result<tokio::sync::mpsc::Receiver<()>, Box<SurfaceError>> {
        if let Some(denied) = history_denial(self, caller, thread_id) {
            return Err(Box::new(denied));
        }
        use tokio::sync::broadcast::error::RecvError;
        if self.is_shutting_down() {
            return Err(Box::new(SurfaceError::new(
                ErrorCode::Unavailable,
                "host_shutting_down",
                "host is shutting down",
                false,
            )));
        }
        let card = self.readable_local_thread(thread_id).map_err(|e| {
            Box::new(match *e {
                SurfaceResult::Error { error } => error,
                _ => SurfaceError::new(
                    ErrorCode::Internal,
                    "internal",
                    "cannot watch the thread",
                    false,
                ),
            })
        })?;
        let (mut live, _) = self.watch(&card.id);
        // One slot: changes in a burst coalesce into one update, and a slow listener never
        // backs up the thread's broadcast.
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = tx.closed() => return,
                    msg = live.recv() => match msg {
                        Ok(crate::api::ThreadLive::Line(line))
                            if matches!(
                                line.event,
                                LogEvent::RunStarted(_)
                                    | LogEvent::RunFinished(_)
                                    | LogEvent::RequestOpened(_)
                                    | LogEvent::RequestResolved(_)
                            ) =>
                        {
                            let _ = tx.try_send(());
                        }
                        Ok(_) => {}
                        // Missed lines may hold a change: say so, the reader rereads.
                        Err(RecvError::Lagged(_)) => {
                            let _ = tx.try_send(());
                        }
                        Err(RecvError::Closed) => return,
                    },
                }
            }
        });
        self.track(&task);
        if self.is_shutting_down() {
            task.abort();
            return Err(Box::new(SurfaceError::new(
                ErrorCode::Unavailable,
                "host_shutting_down",
                "host is shutting down",
                false,
            )));
        }
        Ok(rx)
    }

    async fn thread_replies_inbox(
        &self,
        caller: &Caller,
        args: crate::api::ThreadRepliesInboxArgs,
    ) -> SurfaceResult {
        if outside_client_for_caller(caller).is_none() {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "thread.replies_inbox is for outside MCP clients: a thread gets its children's results as wakes and waits for other replies with thread.wait",
            );
        }
        let now = self.inbox_now();
        let read = self
            .inner
            .reply_inbox
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .read(
                caller.thread_id.as_str(),
                args.after_delivery_id.as_deref(),
                args.limit.map_or(50, |n| n as usize),
                now,
            );
        let read = match read {
            Ok(read) => read,
            Err(crate::api::BadCursor) => {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "afterDeliveryId is not a delivery id this host gave out: pass a nextAfterDeliveryId or deliveryId as it was returned, or leave it out to read from the start",
                );
            }
        };
        match serde_json::to_value(read) {
            Ok(value) => SurfaceResult::ok(value),
            Err(e) => internal(e),
        }
    }

    async fn mailbox_register(
        &self,
        caller: &Caller,
        args: crate::api::MailboxRegisterArgs,
    ) -> SurfaceResult {
        let Some(client) = outside_client_for_caller(caller) else {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "mailbox.register is only for outside MCP clients",
            );
        };
        let now_ms = crate::core::external_mailbox::now_unix_ms();
        match self
            .inner
            .external_mailboxes
            .register_async(
                client.token_id.clone(),
                args.label,
                args.session_hint,
                args.ttl_sec,
                now_ms,
            )
            .await
        {
            Ok(res) => match serde_json::to_value(res) {
                Ok(v) => SurfaceResult::ok(v),
                Err(e) => internal(e),
            },
            Err(e) => SurfaceResult::Error {
                error: e.into_surface_error(),
            },
        }
    }

    async fn mailbox_send(
        &self,
        caller: &Caller,
        args: crate::api::MailboxSendArgs,
    ) -> SurfaceResult {
        if outside_client_for_caller(caller).is_some() {
            return SurfaceResult::err(
                ErrorCode::Unauthenticated,
                "thread_credential_required",
                "mailbox.send requires a live GOAT thread",
                false,
            );
        }
        let mut grant_candidates = vec![caller.thread_id.as_str().to_owned()];
        if let Some(card) = self.inner.store.card(&caller.thread_id)
            && let Some(parent) = card.parent
        {
            grant_candidates.push(parent.thread_id.as_str().to_owned());
        }
        let now_ms = crate::core::external_mailbox::now_unix_ms();
        match self
            .inner
            .external_mailboxes
            .send_async(
                args.peer_id,
                caller.thread_id.as_str().to_owned(),
                "local".to_owned(),
                args.kind.unwrap_or_default(),
                args.text,
                args.in_reply_to_input_id,
                args.client_request_id,
                Some(grant_candidates),
                now_ms,
            )
            .await
        {
            Ok(res) => match serde_json::to_value(res) {
                Ok(v) => SurfaceResult::ok(v),
                Err(e) => internal(e),
            },
            Err(e) => SurfaceResult::Error {
                error: e.into_surface_error(),
            },
        }
    }

    async fn mailbox_read(
        &self,
        caller: &Caller,
        args: crate::api::MailboxReadArgs,
    ) -> SurfaceResult {
        let Some(client) = outside_client_for_caller(caller) else {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "mailbox.read is only for outside MCP clients",
            );
        };
        let now_ms = crate::core::external_mailbox::now_unix_ms();
        match self
            .inner
            .external_mailboxes
            .read_async(
                client.token_id.clone(),
                args.peer_id,
                args.mailbox_token,
                args.after_seq.unwrap_or(0),
                args.limit,
                crate::core::external_mailbox::MAILBOX_PAGE_MAX_BYTES,
                now_ms,
            )
            .await
        {
            Ok(res) => match serde_json::to_value(res) {
                Ok(v) => SurfaceResult::ok(v),
                Err(e) => internal(e),
            },
            Err(e) => SurfaceResult::Error {
                error: e.into_surface_error(),
            },
        }
    }

    async fn mailbox_wait(
        &self,
        caller: &Caller,
        args: crate::api::MailboxWaitArgs,
    ) -> SurfaceResult {
        let Some(client) = outside_client_for_caller(caller) else {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "mailbox.wait is only for outside MCP clients",
            );
        };
        match self
            .inner
            .external_mailboxes
            .wait(
                &client.token_id,
                &args.peer_id,
                &args.mailbox_token,
                args.after_seq.unwrap_or(0),
                args.timeout_ms,
                args.limit,
                crate::core::external_mailbox::MAILBOX_PAGE_MAX_BYTES,
                crate::core::external_mailbox::now_unix_ms,
            )
            .await
        {
            Ok(res) => match serde_json::to_value(res) {
                Ok(v) => SurfaceResult::ok(v),
                Err(e) => internal(e),
            },
            Err(e) => SurfaceResult::Error {
                error: e.into_surface_error(),
            },
        }
    }

    async fn mailbox_close(
        &self,
        caller: &Caller,
        args: crate::api::MailboxCloseArgs,
    ) -> SurfaceResult {
        let Some(client) = outside_client_for_caller(caller) else {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "mailbox.close is only for outside MCP clients",
            );
        };
        let now_ms = crate::core::external_mailbox::now_unix_ms();
        match self
            .inner
            .external_mailboxes
            .close_async(
                client.token_id.clone(),
                args.peer_id,
                args.mailbox_token,
                now_ms,
            )
            .await
        {
            Ok(res) => match serde_json::to_value(res) {
                Ok(v) => SurfaceResult::ok(v),
                Err(e) => internal(e),
            },
            Err(e) => SurfaceResult::Error {
                error: e.into_surface_error(),
            },
        }
    }

    async fn refresh_send_inbox(
        &self,
        caller: &Caller,
        mut result: SurfaceResult,
    ) -> SurfaceResult {
        let Some(outside_client) = outside_client_for_caller(caller) else {
            return result;
        };
        let SurfaceResult::Ok { value, .. } = &mut result else {
            return result;
        };
        let thread = value["threadId"].as_str().map(ThreadId::new);
        let input = value["inputId"].as_str().map(goat2_contracts::InputId::new);
        let baseline_seq = value["baselineSeq"].as_u64();

        // P2-2: Re-attach external mailbox auto-mirroring when a keyed `thread.send { replyTo }`
        // replays after restart, covering both local sends and remote sends (which omit `inbox`).
        if let (Some(peer_id), Some(thread_ref), Some(input_ref), Some(after_seq)) = (
            value["replyTo"].as_str(),
            thread.as_ref(),
            input.as_ref(),
            baseline_seq,
        ) {
            let now_ms = crate::core::external_mailbox::now_unix_ms();
            if self
                .inner
                .external_mailboxes
                .verify_peer_for_token_async(
                    outside_client.token_id.clone(),
                    peer_id.to_owned(),
                    now_ms,
                )
                .await
                .is_ok()
            {
                match crate::mcp::remote_dispatch::resolve_target_host(self, value["host"].as_str())
                {
                    Ok(Some(peer_host)) => {
                        self.watch_remote_for_external_mailbox(
                            caller.clone(),
                            peer_host,
                            peer_id.to_owned(),
                            thread_ref.clone(),
                            input_ref.clone(),
                            after_seq,
                        );
                    }
                    Ok(None) if self.readable_local_thread(thread_ref).is_ok() => {
                        let _ = self
                            .inner
                            .external_mailboxes
                            .grant_reply_async(
                                thread_ref.as_str().to_owned(),
                                peer_id.to_owned(),
                                now_ms,
                            )
                            .await;
                        self.watch_for_external_mailbox(
                            peer_id.to_owned(),
                            thread_ref.clone(),
                            input_ref.clone(),
                            after_seq,
                        );
                    }
                    Ok(None) | Err(_) => {}
                }
            }
        }

        // Only a local send's answer has `inbox` (a send with `host` has none).
        if value.get("inbox").is_none() {
            return result;
        }
        let (Some(thread), Some(input)) = (thread, input) else {
            return result;
        };
        let state = if self.readable_local_thread(&thread).is_ok() {
            self.inbox_state(caller, &thread, &input, value)
        } else {
            "unavailable"
        };
        value["inbox"] = json!(state);
        result
    }

    // v1 `ThreadDiffMcpService.ts:38-56`: authorize before checking the range.
    async fn thread_turn_diff(
        &self,
        caller: &Caller,
        args: crate::api::ThreadTurnDiffArgs,
    ) -> SurfaceResult {
        if let Some(denied) = history_denial(self, caller, &args.thread_id) {
            return denied.into();
        }
        let card = match self.readable_local_thread(&args.thread_id) {
            Ok(card) => card,
            Err(e) => return *e,
        };
        if args.from_turn_count > args.to_turn_count {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_request",
                "fromTurnCount must be at most toTurnCount.",
            );
        }
        if args.from_turn_count == 0 && args.to_turn_count == 0 {
            return SurfaceResult::ok(json!({"threadId": args.thread_id, "fromTurnCount": 0,
                "toTurnCount": 0, "diff": "", "truncated": false}));
        }
        let (patch, source_truncated) = match self
            .inner
            .checkpoints
            .turn_range_patch(
                &args.thread_id,
                card.resolved_cwd(),
                args.from_turn_count,
                args.to_turn_count,
                args.ignore_whitespace.unwrap_or(true),
            )
            .await
        {
            Ok(patch) => patch,
            Err(e) => {
                return err(
                    ErrorCode::Unavailable,
                    "orchestration_error",
                    format!("Unable to read the thread's diff: {e}"),
                );
            }
        };
        // v1 `readBudget.ts:43-56`: cap JSON-escaped bytes, preserving UTF-8 boundaries.
        let mut value = json!({"threadId": args.thread_id, "fromTurnCount": args.from_turn_count,
            "toTurnCount": args.to_turn_count, "diff": "", "truncated": false});
        let budget =
            (256 * 1024usize).saturating_sub(serde_json::to_vec(&value).expect("JSON value").len());
        let mut used = 0;
        let mut end = 0;
        for (at, ch) in patch.char_indices() {
            let size = serde_json::to_string(&ch.to_string())
                .expect("string")
                .len()
                - 2;
            if used + size > budget {
                break;
            }
            used += size;
            end = at + ch.len_utf8();
        }
        value["diff"] = json!(&patch[..end]);
        value["truncated"] = json!(source_truncated || end < patch.len());
        SurfaceResult::ok(value)
    }

    async fn thread_read(&self, caller: &Caller, args: ThreadReadArgs) -> SurfaceResult {
        if outside_client_for_caller(caller).is_none()
            && (args.thread_id != caller.thread_id || args.host.is_some())
            && !crate::bot::capabilities::effective_thread_capabilities(self, &caller.thread_id)
                .history
        {
            return err(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This thread cannot read other conversation history.",
            );
        }
        let view = match args.view.as_deref().map(str::trim) {
            None => ThreadReadView::Default,
            Some("messages") => ThreadReadView::Messages,
            Some("activity") => ThreadReadView::Activity,
            Some("summary") => ThreadReadView::Summary,
            Some(other) => {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    format!(
                        "invalid view '{other}'; expected 'messages', 'activity', or 'summary'"
                    ),
                );
            }
        };
        if args.limit == Some(0) || args.tail == Some(0) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "limit and tail must be at least 1",
            );
        }
        if args.run_limit == Some(0) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "runLimit must be at least 1",
            );
        }
        if args.max_chars_per_item == Some(0) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "maxCharsPerItem must be at least 1",
            );
        }
        let remote_host =
            match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
                Ok(h) => h,
                Err(e) => return e,
            };
        if let Some(peer_host) = remote_host {
            return crate::mcp::remote_dispatch::thread_read_remote(self, caller, &peer_host, args)
                .await;
        }
        let card = match self.readable_local_thread(&args.thread_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        if view == ThreadReadView::Summary {
            let rt = self.runtime_of(&card.id);
            let busy = rt.as_ref().is_some_and(|r| r.busy);
            let report_json = rt.and_then(|r| r.report).map(|(outcome, summary)| {
                json!({
                    "outcome": outcome,
                    "summary": summary,
                })
            });
            let fenced = self.with_fence(card);
            let card_val = card_json(&fenced);
            return SurfaceResult::ok(json!({
                "view": "summary",
                "card": card_val,
                "thread": card_val,
                "lines": [],
                "hasMore": false,
                "nextBefore": serde_json::Value::Null,
                "summaryDigest": {
                    "status": fenced.status,
                    "running": busy,
                    "activeRunId": fenced.active_run_id,
                    "openAsks": fenced.open_asks,
                    "latestAnswerExcerpt": fenced.latest_answer_excerpt,
                    "result": report_json,
                },
            }));
        }
        let limit = args.limit.or(args.tail).unwrap_or(20).clamp(1, 100) as usize;
        let before = args.before.unwrap_or(u64::MAX);
        let after_position = args.after_position;
        let run_limit = args.run_limit.map(|n| n.clamp(1, 50) as usize);
        let max_chars_per_item = args.max_chars_per_item.map(|n| n.clamp(1, 20_000) as usize);
        let store = self.inner.store.clone();
        let id = card.id.clone();
        let page = tokio::task::spawn_blocking(move || store.read_page(&id, before, limit)).await;
        match page {
            Ok(Ok((mut lines, mut store_has_more))) => {
                if let Some(after) = after_position {
                    if lines.first().is_some_and(|l| l.seq <= after) {
                        store_has_more = false;
                    }
                    lines.retain(|l| l.seq > after);
                }
                if view == ThreadReadView::Messages {
                    lines.retain(|l| is_message_view_event(&l.event));
                } else if view == ThreadReadView::Activity {
                    lines.retain(|l| is_activity_view_event(&l.event));
                }
                let mut trimmed_by_runs = false;
                if let Some(max_runs) = run_limit {
                    let mut kept_runs = std::collections::HashSet::new();
                    for line in lines.iter().rev() {
                        if let Some(rid) = log_event_run_id(&line.event)
                            && kept_runs.len() < max_runs
                        {
                            kept_runs.insert(rid);
                        }
                    }
                    let before_len = lines.len();
                    lines.retain(|line| {
                        log_event_run_id(&line.event).is_none_or(|rid| kept_runs.contains(&rid))
                    });
                    if lines.len() < before_len {
                        trimmed_by_runs = true;
                    }
                }
                if let Some(max_chars) = max_chars_per_item {
                    for line in &mut lines {
                        truncate_log_line_text(line, max_chars);
                    }
                }
                let (lines, trimmed_by_bytes) =
                    cap_thread_read_lines(lines, THREAD_READ_PAGE_MAX_BYTES);
                let has_more = store_has_more || trimmed_by_bytes || trimmed_by_runs;
                let next_before = lines.first().map(|l| l.seq);
                let card_val = card_json(&self.with_fence(card));
                let mut response = json!({
                    "card": card_val,
                    "thread": card_val,
                    "lines": lines,
                    "hasMore": has_more,
                    "nextBefore": if has_more { next_before } else { None },
                });
                if let Some(view_name) = view.as_str() {
                    response["view"] = json!(view_name);
                }
                SurfaceResult::ok(response)
            }
            Ok(Err(e)) => internal(e),
            Err(e) => internal(e),
        }
    }

    async fn thread_list(&self, caller: &Caller, args: ThreadListArgs) -> SurfaceResult {
        if outside_client_for_caller(caller).is_none()
            && !crate::bot::capabilities::effective_thread_capabilities(self, &caller.thread_id)
                .history
        {
            return err(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This thread cannot list conversation history.",
            );
        }
        self.thread_list_peer_authorized(caller, args).await
    }

    async fn thread_wait(&self, caller: &Caller, args: ThreadWaitArgs) -> SurfaceResult {
        if args.host.is_some()
            && outside_client_for_caller(caller).is_none()
            && !crate::bot::capabilities::effective_thread_capabilities(self, &caller.thread_id)
                .history
        {
            return err(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This thread cannot read remote conversation history.",
            );
        }
        if let Some(denied) = history_denial(self, caller, &args.thread_id) {
            return denied.into();
        }
        if let Some(ref run_id) = args.run_id
            && run_id.as_str().trim().is_empty()
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "runId must not be empty",
            );
        }
        if args.reply_mode() {
            return self.thread_wait_reply(caller, args).await;
        }
        let remote_host =
            match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
                Ok(h) => h,
                Err(e) => return e,
            };
        if let Some(peer_host) = remote_host {
            return err(
                ErrorCode::Unavailable,
                "not_supported",
                format!(
                    "Remote thread.wait on host '{peer_host}' waits only for a reply: pass afterSeq (thread.send's baselineSeq), inputId or returnReply"
                ),
            );
        }
        let card = match self.readable_local_thread(&args.thread_id) {
            Ok(c) if c.id != caller.thread_id => c,
            Ok(_) => {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "cannot wait on itself",
                );
            }
            Err(e) => return *e,
        };
        let max_wait = self.inner.opts.max_wait;
        let total_budget = args
            .timeout_ms
            .map_or(max_wait, |ms| Duration::from_millis(ms).min(max_wait));
        let deadline = tokio::time::Instant::now() + total_budget;

        let mut base_result = if let Some(ref wanted_run) = args.run_id {
            let active_matches = self
                .runtime_of(&card.id)
                .and_then(|rt| rt.active_run)
                .as_ref()
                == Some(wanted_run);
            if active_matches {
                let budget = Some(total_budget.as_millis() as u64);
                self.wait_run_end(caller, &card.id, Some(wanted_run), budget)
                    .await
            } else {
                let lines = match self.whole_log(&card.id).await {
                    Ok(lines) => lines,
                    Err(e) => return *e,
                };
                if let Some(finished) = lines.iter().rev().find_map(|l| match &l.event {
                    LogEvent::RunFinished(f) if f.run_id == *wanted_run => Some(f),
                    _ => None,
                }) {
                    SurfaceResult::ok(json!({
                        "released": "completed",
                        "runId": wanted_run,
                        "outcome": finished.outcome,
                        "card": card_json(&self.with_fence(card.clone())),
                    }))
                } else if lines
                    .iter()
                    .any(|l| matches!(&l.event, LogEvent::RunStarted(s) if s.run_id == *wanted_run))
                {
                    SurfaceResult::ok(json!({
                        "released": "unknown",
                        "runId": wanted_run,
                        "card": card_json(&self.with_fence(card.clone())),
                    }))
                } else {
                    return err(
                        ErrorCode::NotFound,
                        "run_not_found",
                        format!("no run {} on thread {}", wanted_run, card.id),
                    );
                }
            }
        } else {
            self.wait_run_end(caller, &card.id, None, args.timeout_ms)
                .await
        };

        if args.until_delegated_work_settled == Some(true) {
            loop {
                let SurfaceResult::Ok { ref mut value, .. } = base_result else {
                    return base_result;
                };
                if value.get("waitTimedOut") == Some(&json!(true))
                    || value.get("released") == Some(&json!("promoted_to_background"))
                {
                    value["delegatedWorkSettled"] = json!(false);
                    return base_result;
                }
                // The caller never waits on its own run (it may be a busy child of the target).
                let busy_child = self.inner.store.cards().into_iter().find(|c| {
                    c.id != caller.thread_id
                        && self.is_owned_child_or_launch(&card.id, c)
                        && self.runtime_of(&c.id).is_some_and(|rt| rt.busy)
                });
                let wait_target = if let Some(child) = busy_child {
                    Some(child.id)
                } else if self.runtime_of(&card.id).is_some_and(|rt| rt.busy) {
                    Some(card.id.clone())
                } else {
                    None
                };
                let Some(next_target) = wait_target else {
                    value["delegatedWorkSettled"] = json!(true);
                    return base_result;
                };
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    return SurfaceResult::ok(json!({
                        "released": "timeout",
                        "waitTimedOut": true,
                        "delegatedWorkSettled": false,
                        "childThreadId": card.id,
                        "next": "Do not poll: delegated work wakes this thread when it settles.",
                    }));
                }
                base_result = self
                    .wait_run_end(
                        caller,
                        &next_target,
                        None,
                        Some(remaining.as_millis() as u64),
                    )
                    .await;
            }
        }

        base_result
    }

    async fn authorize_thread_interrupt(
        &self,
        caller: &Caller,
        args: &crate::api::ThreadInterruptArgs,
    ) -> Result<(), SurfaceError> {
        // A thread on another machine is authorized there, against its launch binding.
        match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
            Ok(Some(_)) => return Ok(()),
            Ok(None) => {}
            Err(SurfaceResult::Error { error }) => return Err(error),
            Err(_) => {
                return Err(SurfaceError::new(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "invalid host",
                    false,
                ));
            }
        }
        let card = self
            .own_child_or_launch(caller, &args.thread_id)
            .map_err(refusal)?;
        if let Some(client) = outside_client_for_caller(caller)
            && client.runtime_mode_ceiling().is_none_or(|ceiling| {
                crate::bot::routing::exceeds(&ceiling, &card.engine.runtime_mode)
            })
        {
            return Err(SurfaceError::new(
                ErrorCode::PermissionDenied,
                "runtime_mode_escalation_denied",
                format!(
                    "Thread {} runs in {} mode, above this client token's {} mode.",
                    card.id,
                    card.engine.runtime_mode.as_str(),
                    client.mode.as_str()
                ),
                false,
            ));
        }
        Ok(())
    }

    async fn thread_interrupt(
        &self,
        caller: &Caller,
        args: crate::api::ThreadInterruptArgs,
    ) -> SurfaceResult {
        match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
            Ok(Some(peer_host)) => {
                return crate::mcp::remote_dispatch::thread_interrupt_remote(
                    self, caller, &peer_host, args,
                )
                .await;
            }
            Ok(None) => {}
            Err(e) => return e,
        }
        if let Err(error) = self.authorize_thread_interrupt(caller, &args).await {
            return error.into();
        }
        if args.stop_cascade {
            return err(
                ErrorCode::Unavailable,
                "not_available",
                "stopCascade is not available yet",
            );
        }
        // Held across the interrupt as thread_stop holds it across Msg::Stop: a call whose run
        // has ended (or was fenced by a person's Stop) interrupts nothing (lane E P2).
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        if let Err(error) = self.authorize_thread_interrupt(caller, &args).await {
            return error.into();
        }
        let id = args.thread_id.clone();
        let input = crate::api::InterruptArgs {
            thread_id: args.thread_id,
            run_id: args.run_id,
            reason: args.reason,
            stopped_by: None,
            stop_cascade: false,
            client_request_id: Some(mcp_command_key(
                caller,
                "thread.interrupt",
                &args.client_request_id,
            )),
        };
        let interrupt_result = if let Some(client) = outside_client_for_caller(caller) {
            let Some(ceiling) = client.runtime_mode_ceiling() else {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "capability_denied",
                    "This tool changes the environment, and this MCP client was approved for read-only access.",
                    false,
                );
            };
            self.interrupt_thread_with_ceiling(input, false, ceiling)
                .await
        } else {
            self.interrupt_thread(input, false).await
        };
        match interrupt_result {
            // v1's result shape (entries/thread.ts thread.interrupt): stopCascade and
            // childrenStopped are echoed so v1 callers reading them keep working.
            Ok(outcome) => SurfaceResult::ok(json!({
                "threadId": id,
                "runId": outcome.run_id,
                "status": outcome.status,
                "stopCascade": outcome.stop_cascade,
                "childrenStopped": outcome.children_stopped,
            })),
            Err(r) => {
                let e = crate::api::command_error(r.code, r.message);
                SurfaceResult::err(e.code, e.reason, e.message, e.retryable)
            }
        }
    }

    async fn thread_stop(&self, caller: &Caller, args: ThreadStopArgs) -> SurfaceResult {
        match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
            Ok(Some(peer_host)) => {
                return crate::mcp::remote_dispatch::thread_stop_remote(
                    self,
                    caller,
                    &peer_host,
                    args.thread_id,
                )
                .await;
            }
            Ok(None) => {}
            Err(e) => return e,
        }
        let card = match self.own_child_or_launch(caller, &args.thread_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        match ask(self, &card.id, |tx| Msg::Stop {
            hold: false,
            reply: Some(tx),
        })
        .await
        {
            Ok(run) => SurfaceResult::ok(json!({ "threadId": card.id, "stoppedRunId": run })),
            Err(r) => internal(r.message),
        }
    }

    async fn report_result(&self, caller: &Caller, args: ReportResultArgs) -> SurfaceResult {
        if caller.kind != ThreadKind::Worker {
            return err(
                ErrorCode::FailedPrecondition,
                "not_a_worker",
                "only a worker thread reports a result to its parent",
            );
        }
        if let Some(ref target_run) = args.run_id {
            if target_run.as_str().trim().is_empty() {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "runId must not be empty",
                );
            }
            if target_run != &caller.run_id {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_run",
                    format!(
                        "runId '{}' does not match active run '{}'",
                        target_run, caller.run_id
                    ),
                );
            }
        }
        let branch = if let Some(ref raw) = args.branch {
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.chars().count() > 512 {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "branch must be 1 to 512 characters",
                );
            }
            Some(trimmed.to_owned())
        } else {
            None
        };
        let commits = if let Some(ref raw_commits) = args.commits {
            if raw_commits.len() > 100 {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "commits accepts at most 100 entries",
                );
            }
            let mut cleaned = Vec::with_capacity(raw_commits.len());
            for c in raw_commits {
                let trimmed = c.trim();
                if !(4..=64).contains(&trimmed.len())
                    || !trimmed.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        format!("invalid commit SHA '{c}'"),
                    );
                }
                cleaned.push(trimmed.to_owned());
            }
            Some(cleaned)
        } else {
            None
        };
        let pull_requests = if let Some(ref raw_prs) = args.pull_requests {
            if raw_prs.len() > 20 {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "pullRequests accepts at most 20 entries",
                );
            }
            let mut cleaned = Vec::with_capacity(raw_prs.len());
            for pr in raw_prs {
                let trimmed = pr.trim();
                let Ok(parsed) = url::Url::parse(trimmed) else {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        format!("invalid pull request URL '{pr}'"),
                    );
                };
                if !matches!(parsed.scheme(), "http" | "https")
                    || parsed.host_str().is_none_or(str::is_empty)
                {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        format!("pull request URL must use http or https: '{pr}'"),
                    );
                }
                cleaned.push(trimmed.to_owned());
            }
            Some(cleaned)
        } else {
            None
        };
        let tests = if let Some(ref raw_tests) = args.tests {
            if raw_tests.len() > 100 {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "tests accepts at most 100 entries",
                );
            }
            let mut cleaned = Vec::with_capacity(raw_tests.len());
            for t in raw_tests {
                let trimmed = t.trim();
                if trimmed.is_empty() {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "test entries must not be empty",
                    );
                }
                cleaned.push(trimmed.to_owned());
            }
            Some(cleaned)
        } else {
            None
        };
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let mut full_summary = args.summary;
        if let Some(ref b) = branch {
            full_summary.push_str(&format!("\nBranch: {b}"));
        }
        if let Some(ref c) = commits
            && !c.is_empty()
        {
            full_summary.push_str(&format!("\nCommits: {}", c.join(", ")));
        }
        if let Some(ref prs) = pull_requests
            && !prs.is_empty()
        {
            full_summary.push_str(&format!("\nPull requests: {}", prs.join(", ")));
        }
        if let Some(ref ts) = tests
            && !ts.is_empty()
        {
            full_summary.push_str(&format!("\nTests: {}", ts.join("; ")));
        }
        let summary = goat2_contracts::text::clamp_bytes(
            &full_summary,
            goat2_contracts::limits::CHILD_SUMMARY_MAX_BYTES,
        );
        let outcome = match args.outcome {
            crate::api::ReportOutcome::Succeeded => goat2_contracts::ThreadReportOutcome::Succeeded,
            crate::api::ReportOutcome::Failed => goat2_contracts::ThreadReportOutcome::Failed,
            crate::api::ReportOutcome::Blocked => goat2_contracts::ThreadReportOutcome::Blocked,
            crate::api::ReportOutcome::Cancelled => goat2_contracts::ThreadReportOutcome::Cancelled,
        };
        if let Err(e) = self.append(
            &caller.thread_id,
            vec![LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    report: Some(Some(goat2_contracts::ThreadReport {
                        run_id: caller.run_id.clone(),
                        outcome,
                        summary: summary.clone(),
                    })),
                    ..Default::default()
                },
            ))],
        ) {
            return internal(e);
        }
        self.runtime_update(&caller.thread_id, |rt| {
            rt.report = Some((args.outcome, summary))
        });
        let mut out = json!({
            "recorded": true,
            "runId": caller.run_id,
            "next": "The parent receives it when this run ends.",
        });
        if let Some(b) = branch {
            out["branch"] = json!(b);
        }
        if let Some(c) = commits {
            out["commits"] = json!(c);
        }
        if let Some(prs) = pull_requests {
            out["pullRequests"] = json!(prs);
        }
        if let Some(ts) = tests {
            out["tests"] = json!(ts);
        }
        SurfaceResult::ok(out)
    }

    async fn thread_launch(
        &self,
        caller: &Caller,
        args: crate::api::ThreadLaunchArgs,
    ) -> SurfaceResult {
        crate::mcp::remote_dispatch::thread_launch(self, caller, args).await
    }

    async fn task_create(
        &self,
        caller: &Caller,
        args: crate::api::TaskCreateArgs,
    ) -> SurfaceResult {
        crate::mcp::remote_dispatch::task_create(self, caller, args).await
    }

    async fn thread_status(
        &self,
        caller: &Caller,
        args: crate::api::ThreadStatusArgs,
    ) -> SurfaceResult {
        if args.host.is_some()
            && outside_client_for_caller(caller).is_none()
            && !crate::bot::capabilities::effective_thread_capabilities(self, &caller.thread_id)
                .history
        {
            return err(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This thread cannot read remote conversation history.",
            );
        }
        if let Some(denied) = history_denial(self, caller, &args.thread_id) {
            return denied.into();
        }
        crate::mcp::remote_dispatch::thread_status(self, caller, args).await
    }

    async fn origin_report(
        &self,
        caller: &Caller,
        args: crate::api::OriginReportArgs,
    ) -> SurfaceResult {
        crate::mcp::remote_dispatch::origin_report(self, caller, args).await
    }

    async fn artifact_pull(
        &self,
        caller: &Caller,
        args: crate::api::ArtifactPullArgs,
    ) -> SurfaceResult {
        crate::mcp::remote_dispatch::artifact_transfer::pull(self, caller, args).await
    }

    async fn artifact_push(
        &self,
        caller: &Caller,
        args: crate::api::ArtifactPushArgs,
    ) -> SurfaceResult {
        crate::mcp::remote_dispatch::artifact_transfer::push(self, caller, args).await
    }

    async fn memory_search(
        &self,
        caller: &Caller,
        args: crate::api::MemorySearchArgs,
    ) -> SurfaceResult {
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        let bot_scope = caller_bot_memory_scope(self, caller);
        crate::memory::mcp::handle_search_with_scope(&self.inner.memory, caller, args, &bot_scope)
            .await
    }

    async fn memory_read(
        &self,
        caller: &Caller,
        args: crate::api::MemoryReadArgs,
    ) -> SurfaceResult {
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        let bot_scope = caller_bot_memory_scope(self, caller);
        crate::memory::mcp::handle_read_with_scope(&self.inner.memory, caller, args, &bot_scope)
            .await
    }

    async fn memory_edit(
        &self,
        caller: &Caller,
        args: crate::api::MemoryEditArgs,
    ) -> SurfaceResult {
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        let bot_scope = caller_bot_memory_scope(self, caller);
        crate::memory::mcp::handle_edit_with_scope(&self.inner.memory, caller, args, &bot_scope)
            .await
    }

    async fn memory_remember(
        &self,
        caller: &Caller,
        args: crate::api::MemoryRememberArgs,
    ) -> SurfaceResult {
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        let card = self.inner.store.card(&caller.thread_id);
        let default_project = Some(crate::memory::mcp::derive_project_key(
            card.as_ref()
                .and_then(|c| c.project_id.as_ref().map(|p| p.as_str())),
            card.as_ref().map(|c| c.engine.cwd.as_str()),
            &caller.thread_id,
        ));
        let bot_scope = caller_bot_memory_scope(self, caller);
        crate::memory::mcp::handle_remember_with_scope(
            &self.inner.memory,
            caller,
            args,
            default_project,
            &bot_scope,
        )
        .await
    }

    async fn memory_forget(
        &self,
        caller: &Caller,
        args: crate::api::MemoryForgetArgs,
    ) -> SurfaceResult {
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        let bot_scope = caller_bot_memory_scope(self, caller);
        crate::memory::mcp::handle_forget_with_scope(&self.inner.memory, caller, args, &bot_scope)
            .await
    }

    async fn memory_source(
        &self,
        caller: &Caller,
        args: crate::api::MemorySourceArgs,
    ) -> SurfaceResult {
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        let bot_scope = caller_bot_memory_scope(self, caller);
        crate::memory::mcp::handle_source_with_scope(&self.inner.memory, caller, args, &bot_scope)
            .await
    }

    async fn memory_status(
        &self,
        caller: &Caller,
        _args: crate::api::MemoryStatusArgs,
    ) -> SurfaceResult {
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        let bot_scope = caller_bot_memory_scope(self, caller);
        crate::memory::mcp::handle_status_with_scope(&self.inner.memory, caller, &bot_scope).await
    }

    async fn authorize_schedule_write(
        &self,
        caller: &Caller,
        path: &str,
        target_task_id: Option<&str>,
        mutates_execution: bool,
    ) -> Result<(), SurfaceResult> {
        crate::scheduled_tasks::gate::fence_and_authorize_schedule_write(
            self,
            caller,
            path,
            target_task_id,
            mutates_execution,
        )
        .await
        .map(|_fenced| ())
    }

    async fn schedule_create(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleCreateArgs,
    ) -> SurfaceResult {
        if let Err(msg) = crate::mcp::schedule::validate_create(&args) {
            return err(ErrorCode::InvalidRequest, "invalid_params", msg);
        }
        if args.fresh_session == Some(true) {
            return err(
                ErrorCode::Unavailable,
                "not_available",
                "freshSession is not available yet; use bindToCurrentThread: false for a fresh thread per run",
            );
        }
        if args.schedule.kind == crate::mcp::schedule::ScheduleTriggerKind::Webhook {
            return err(
                ErrorCode::Unavailable,
                "not_available",
                "webhook scheduled tasks are not available yet; use interval or fixed_time schedules",
            );
        }
        let _fenced = match crate::scheduled_tasks::gate::fence_and_authorize_schedule_write(
            self,
            caller,
            "schedule.create",
            None,
            true,
        )
        .await
        {
            Ok(guard) => guard,
            Err(res) => return res,
        };
        let card = self.inner.store.card(&caller.thread_id);
        let caller_project_id = card
            .as_ref()
            .and_then(|c| c.project_id.as_ref())
            .map(|p| p.as_str().to_owned())
            .unwrap_or_else(|| "default".to_owned());
        let target_project_id = args
            .project_id
            .as_deref()
            .map(str::trim)
            .map(str::to_owned)
            .unwrap_or_else(|| caller_project_id.clone());

        if let Some(explicit_pid) = args.project_id.as_deref().map(str::trim)
            && explicit_pid != caller_project_id
            && let Ok(projects) = &self.inner.projects
        {
            let listed = projects.list(false);
            if !listed.is_empty() && !listed.iter().any(|p| p.id.as_str() == explicit_pid) {
                return err(
                    ErrorCode::NotFound,
                    "project_not_found",
                    format!("project '{explicit_pid}' not found"),
                );
            }
        }

        let same_project = target_project_id == caller_project_id;
        if !same_project && args.bind_to_current_thread == Some(true) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "bindToCurrentThread cannot be true when targeting another project",
            );
        }
        let bind = args.bind_to_current_thread.unwrap_or(same_project);
        let bound_thread_id = if bind {
            Some(caller.thread_id.as_str().to_owned())
        } else {
            None
        };

        let title = args
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| derive_schedule_title(&args.prompt));

        let (schedule, webhook_secret, webhook_signature_secret_ref) =
            convert_schedule_trigger(&args.schedule);

        let policy = args
            .notification_policy
            .map(convert_notification_policy)
            .unwrap_or(crate::scheduled_tasks::StoredNotificationPolicy::AllRuns);

        let (creator_model_selection, creator_runtime_mode, creator_cwd) = match card.as_ref() {
            Some(c) => (
                Some(c.engine.model_selection.clone()),
                Some(normalize_runtime_mode(&c.engine.runtime_mode)),
                Some(c.resolved_cwd().to_owned()),
            ),
            None => (
                None,
                Some(goat2_contracts::RuntimeMode::ApprovalRequired),
                None,
            ),
        };

        let req = crate::scheduled_tasks::CreateTaskRequest {
            project_id: target_project_id,
            title,
            prompt: args.prompt,
            enabled: args.enabled.unwrap_or(true),
            bound_thread_id,
            fresh_session: false,
            schedule,
            notification_policy: policy,
            webhook_secret,
            webhook_signature_secret_ref,
            creator_model_selection,
            creator_runtime_mode,
            creator_cwd,
        };
        match self.inner.scheduled_tasks.create_task(req) {
            Ok(view) => {
                if caller.kind == ThreadKind::Bot {
                    crate::bot::guards::schedule_created(self, &caller.run_id);
                }
                SurfaceResult::ok(view)
            }
            Err(e) => schedule_error_to_surface(e),
        }
    }

    async fn schedule_list(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleListArgs,
    ) -> SurfaceResult {
        if let Err(msg) = crate::mcp::schedule::validate_list(&args) {
            return err(ErrorCode::InvalidRequest, "invalid_params", msg);
        }
        let card = self.inner.store.card(&caller.thread_id);
        let caller_project_id = card
            .as_ref()
            .and_then(|c| c.project_id.as_ref())
            .map(|p| p.as_str().to_owned())
            .unwrap_or_else(|| "default".to_owned());
        let filter_project = args
            .project_id
            .as_deref()
            .map(str::trim)
            .map(str::to_owned)
            .unwrap_or(caller_project_id);

        match self
            .inner
            .scheduled_tasks
            .list_tasks(Some(filter_project.as_str()))
        {
            Ok(tasks) => SurfaceResult::ok(json!({ "tasks": tasks })),
            Err(e) => schedule_error_to_surface(e),
        }
    }

    async fn schedule_update(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleUpdateArgs,
    ) -> SurfaceResult {
        if let Err(msg) = crate::mcp::schedule::validate_update(&args) {
            return err(ErrorCode::InvalidRequest, "invalid_params", msg);
        }
        if args.fresh_session == Some(true) {
            return err(
                ErrorCode::Unavailable,
                "not_available",
                "freshSession is not available yet; use bindToCurrentThread: false for a fresh thread per run",
            );
        }
        if args
            .schedule
            .as_ref()
            .is_some_and(|s| s.kind == crate::mcp::schedule::ScheduleTriggerKind::Webhook)
        {
            return err(
                ErrorCode::Unavailable,
                "not_available",
                "webhook scheduled tasks are not available yet; use interval or fixed_time schedules",
            );
        }
        let mutates_execution = args.prompt.is_some()
            || args.schedule.is_some()
            || args.bind_to_current_thread.is_some()
            || args.enabled == Some(true);
        let _fenced = match crate::scheduled_tasks::gate::fence_and_authorize_schedule_write(
            self,
            caller,
            "schedule.update",
            Some(&args.scheduled_task_id),
            mutates_execution,
        )
        .await
        {
            Ok(guard) => guard,
            Err(res) => return res,
        };
        let Some(card) = self.inner.store.card(&caller.thread_id) else {
            return err(
                ErrorCode::NotFound,
                "thread_not_found",
                "calling thread not found",
            );
        };
        let caller_project_id = card
            .project_id
            .as_ref()
            .map(|p| p.as_str().to_owned())
            .unwrap_or_else(|| "default".to_owned());
        let caller_mode = normalize_runtime_mode(&card.engine.runtime_mode);

        // Enforce privilege ceiling before modifying prompt, schedule, binding, or enabling:
        // a restricted thread must never escalate by editing a higher-privilege task.
        let existing = match self.inner.scheduled_tasks.get_task(&args.scheduled_task_id) {
            Ok(Some(task)) => task,
            Ok(None) => {
                return err(
                    ErrorCode::NotFound,
                    "scheduled_task_not_found",
                    format!("scheduled task '{}' not found", args.scheduled_task_id),
                );
            }
            Err(e) => return schedule_error_to_surface(e),
        };
        if existing.project_id != caller_project_id {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                format!(
                    "scheduled task '{}' belongs to a different project",
                    args.scheduled_task_id
                ),
            );
        }

        let effective_mode = if let Some(bound_id) = existing.bound_thread_id.as_deref() {
            self.inner
                .store
                .card(&ThreadId::new(bound_id.to_owned()))
                .map(|c| normalize_runtime_mode(&c.engine.runtime_mode))
                .unwrap_or(goat2_contracts::RuntimeMode::FullAccess)
        } else {
            existing
                .creator_runtime_mode
                .as_ref()
                .map(normalize_runtime_mode)
                .unwrap_or(goat2_contracts::RuntimeMode::FullAccess)
        };

        let mutates_execution = args.prompt.is_some()
            || args.schedule.is_some()
            || args.bind_to_current_thread.is_some()
            || args.enabled == Some(true);
        if mutates_execution && runtime_mode_rank(&caller_mode) < runtime_mode_rank(&effective_mode)
        {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "caller runtime mode cannot modify a higher-privilege scheduled task",
            );
        }

        let title = match args.title {
            None => None,
            Some(Some(t)) => Some(t),
            Some(None) => {
                // Explicit null title: re-derive from updated or existing prompt.
                let base_prompt = args
                    .prompt
                    .as_deref()
                    .unwrap_or(&existing.prompt)
                    .to_owned();
                Some(derive_schedule_title(&base_prompt))
            }
        };

        let bound_thread_id = match args.bind_to_current_thread {
            None => None,
            Some(true) => Some(Some(caller.thread_id.as_str().to_owned())),
            Some(false) => Some(None),
        };

        // When unbinding to fresh-thread mode, never exceed the caller's or existing task's mode.
        let updated_creator_runtime_mode = if args.bind_to_current_thread == Some(false) {
            let capped = if runtime_mode_rank(&caller_mode) <= runtime_mode_rank(&effective_mode) {
                caller_mode
            } else {
                effective_mode
            };
            Some(capped)
        } else {
            None
        };

        let (
            schedule,
            preserve_webhook_filters,
            preserve_webhook_dedupe,
            webhook_secret,
            webhook_signature_secret_ref,
        ) = match &args.schedule {
            None => (None, false, false, None, None),
            Some(trigger) => {
                let (sched, secret, secret_ref) = convert_schedule_trigger(trigger);
                let is_wh = matches!(
                    trigger.kind,
                    crate::mcp::schedule::ScheduleTriggerKind::Webhook
                );
                let preserve_filters = is_wh && trigger.filters.is_none();
                let preserve_dedupe = is_wh && trigger.dedupe.is_none();
                let sig_cleared = is_wh
                    && match &trigger.signature {
                        None | Some(None) => true,
                        Some(Some(_)) => false,
                    };
                let (wh_secret, wh_secret_ref) = if sig_cleared {
                    (Some(None), Some(None))
                } else {
                    (secret.map(Some), secret_ref.map(Some))
                };
                (
                    Some(sched),
                    preserve_filters,
                    preserve_dedupe,
                    wh_secret,
                    wh_secret_ref,
                )
            }
        };

        let req = crate::scheduled_tasks::UpdateTaskRequest {
            id: args.scheduled_task_id,
            caller_project_id: Some(caller_project_id),
            title,
            prompt: args.prompt,
            enabled: args.enabled,
            bound_thread_id,
            fresh_session: args.fresh_session,
            schedule,
            notification_policy: args.notification_policy.map(convert_notification_policy),
            webhook_filters: None,
            preserve_webhook_filters,
            preserve_webhook_dedupe,
            webhook_secret,
            webhook_signature_secret_ref,
            creator_runtime_mode: updated_creator_runtime_mode,
        };
        match self.inner.scheduled_tasks.update_task(req) {
            Ok(view) => SurfaceResult::ok(view),
            Err(e) => schedule_error_to_surface(e),
        }
    }

    async fn schedule_delete(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleDeleteArgs,
    ) -> SurfaceResult {
        if let Err(msg) = crate::mcp::schedule::validate_delete(&args) {
            return err(ErrorCode::InvalidRequest, "invalid_params", msg);
        }
        let _fenced = match crate::scheduled_tasks::gate::fence_and_authorize_schedule_write(
            self,
            caller,
            "schedule.delete",
            Some(&args.scheduled_task_id),
            true,
        )
        .await
        {
            Ok(guard) => guard,
            Err(res) => return res,
        };
        let caller_project_id = self
            .inner
            .store
            .card(&caller.thread_id)
            .and_then(|c| c.project_id)
            .map(|p| p.as_str().to_owned())
            .unwrap_or_else(|| "default".to_owned());

        match self
            .inner
            .scheduled_tasks
            .delete_task(&args.scheduled_task_id, Some(&caller_project_id))
        {
            Ok(true) => SurfaceResult::ok(json!({
                "scheduledTaskId": args.scheduled_task_id,
                "deleted": true,
            })),
            Ok(false) => err(
                ErrorCode::NotFound,
                "scheduled_task_not_found",
                format!("scheduled task '{}' not found", args.scheduled_task_id),
            ),
            Err(e) => schedule_error_to_surface(e),
        }
    }

    async fn schedule_run(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleRunArgs,
    ) -> SurfaceResult {
        if let Err(msg) = crate::mcp::schedule::validate_run(&args) {
            return err(ErrorCode::InvalidRequest, "invalid_params", msg);
        }
        // Fence and authorize before dispatching; drop the fence guard BEFORE awaiting `run_now`
        // so dispatching into a task bound to `caller.thread_id` can never deadlock with the
        // calling thread's actor (which acquires `fence_lock` when finishing runs).
        let fenced = match crate::scheduled_tasks::gate::fence_and_authorize_schedule_write(
            self,
            caller,
            "schedule.run",
            Some(&args.task_id),
            true,
        )
        .await
        {
            Ok(guard) => guard,
            Err(res) => return res,
        };
        let Some(card) = self.inner.store.card(&caller.thread_id) else {
            return err(
                ErrorCode::NotFound,
                "thread_not_found",
                "calling thread not found",
            );
        };
        if !matches!(
            card.engine.runtime_mode,
            goat2_contracts::RuntimeMode::FullAccess
        ) {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "schedule.run requires full-access runtime mode",
            );
        }
        let caller_project_id = card
            .project_id
            .as_ref()
            .map(|p| p.as_str().to_owned())
            .unwrap_or_else(|| "default".to_owned());
        drop(fenced);

        match self
            .inner
            .scheduled_tasks
            .run_now(self, &args.task_id, Some(&caller_project_id))
            .await
        {
            Ok(outcome) => SurfaceResult::ok(outcome.to_mcp_json()),
            Err(e) => schedule_error_to_surface(e),
        }
    }

    async fn schedule_delivery_list(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleDeliveryListArgs,
    ) -> SurfaceResult {
        if let Err(msg) = crate::mcp::schedule::validate_delivery_list(&args) {
            return err(ErrorCode::InvalidRequest, "invalid_params", msg);
        }
        let caller_project_id = self
            .inner
            .store
            .card(&caller.thread_id)
            .and_then(|c| c.project_id)
            .map(|p| p.as_str().to_owned())
            .unwrap_or_else(|| "default".to_owned());

        match self
            .inner
            .scheduled_tasks
            .list_deliveries(&args.scheduled_task_id, Some(&caller_project_id))
        {
            Ok(deliveries) => SurfaceResult::ok(json!({ "deliveries": deliveries })),
            Err(e) => schedule_error_to_surface(e),
        }
    }

    async fn scheduler_status(
        &self,
        _caller: &Caller,
        args: crate::mcp::schedule::SchedulerStatusArgs,
    ) -> SurfaceResult {
        crate::mcp::schedule::execute_scheduler_status(self, args).await
    }

    async fn user_send(&self, caller: &Caller, args: UserSendArgs) -> SurfaceResult {
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        // Nothing awaits from here to the write: the brain confirmation must still be good now.
        if caller.kind == ThreadKind::Bot
            && let Err(why) = crate::bot::output_still_valid(self, &caller.thread_id)
        {
            return err(ErrorCode::FailedPrecondition, "brain_fenced", why);
        }
        let mut first = false;
        if caller.kind == ThreadKind::Bot {
            // A bot run can carry several messages: one ack per message and one to three result
            // messages per message (guards::MAX_RESULT_BUBBLES).
            first = crate::bot::guards::may_send(self, &caller.run_id, args.kind.clone());
            if first {
                self.runtime_update(&caller.thread_id, |rt| {
                    rt.notified.insert(args.kind.clone());
                });
            }
        } else {
            self.runtime_update(&caller.thread_id, |rt| {
                first = rt.notified.insert(args.kind.clone())
            });
        }
        if !first {
            if caller.kind == ThreadKind::Bot && args.kind == goat2_contracts::NotifyKind::Result {
                return err(
                    ErrorCode::Conflict,
                    "already_sent",
                    "this reply already has its result messages (at most 3 per message from the person)",
                );
            }
            return err(
                ErrorCode::Conflict,
                "already_sent",
                "this run already sent that kind of message",
            );
        }
        match self.append(
            &caller.thread_id,
            vec![LogEvent::UserNotified(UserNotified {
                stall: None,
                run_id: Some(caller.run_id.clone()),
                kind: args.kind.clone(),
                text: args.text.clone(),
                // Written by the agent's own session (v1 ChannelLedger source "session").
                source: Some(goat2_contracts::NotificationSource::Session),
            })],
        ) {
            Ok(_) => {
                if caller.kind == ThreadKind::Bot {
                    crate::bot::guards::sent(self, &caller.run_id, args.kind, &args.text);
                }
                SurfaceResult::ok(json!({ "sent": true }))
            }
            Err(e) => internal(e),
        }
    }

    async fn authorize_thread_fork(
        &self,
        caller: &Caller,
        args: &crate::api::ThreadForkArgs,
    ) -> Result<(), SurfaceError> {
        self.mcp_fork_target(caller, args.thread_id.as_ref())
            .map_err(|e| *e)
    }

    async fn thread_fork(
        &self,
        caller: &Caller,
        args: crate::api::ThreadForkArgs,
    ) -> SurfaceResult {
        if let Err(error) = self.authorize_thread_fork(caller, &args).await {
            return error.into();
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        if let Err(e) = self.mcp_fork_target(caller, args.thread_id.as_ref()) {
            return (*e).into();
        }
        if self.is_thread_in_plan_mode(&caller.thread_id) {
            if fork_worktree_options(args.workspace.clone()).is_some() {
                return crate::core::plan_mode_read_only_error("thread.fork (worktree)");
            }
            let source_id = args.thread_id.as_ref().unwrap_or(&caller.thread_id);
            if !self.is_thread_in_plan_mode(source_id) {
                return crate::core::interaction_mode_escalation_denied_error("thread.fork");
            }
        }
        // The coordinator asks the source actor only when that source is idle. If it is the
        // caller, this fence keeps its active run published, so that actor is never awaited.
        let run_id = match args.source_point {
            crate::api::MergeBackSourcePoint::LatestStable => None,
            crate::api::MergeBackSourcePoint::Run { run_id } => Some(run_id),
            crate::api::MergeBackSourcePoint::Checkpoint { .. } => {
                return err(
                    ErrorCode::Unavailable,
                    "not_available",
                    "checkpoint fork is not available yet",
                );
            }
        };
        let worktree = fork_worktree_options(args.workspace);
        let command = crate::api::Command::ForkThread {
            capabilities: args.capabilities,
            req_id: "mcp".into(),
            client_request_id: mcp_command_key(caller, "thread.fork", &args.client_request_id),
            thread_id: args.thread_id.unwrap_or_else(|| caller.thread_id.clone()),
            parent: Some(caller.thread_id.clone()),
            run_id,
            // v1 decodes the title as TrimmedNonEmptyString (baseSchemas.ts:10-19): stored trimmed.
            title: args.title.map(|title| title.trim().to_string()),
            worktree,
            machine: None,
        };
        command_surface(super::commands::handle(self, command).await)
    }

    async fn authorize_thread_merge_back(
        &self,
        caller: &Caller,
        args: &crate::api::ThreadMergeBackArgs,
    ) -> Result<(), SurfaceError> {
        self.mcp_fork_target(caller, args.source_thread_id.as_ref())
            .map_err(|e| *e)?;
        self.mcp_fork_target(caller, Some(&args.target_thread_id))
            .map_err(|e| *e)
    }

    async fn thread_merge_back(
        &self,
        caller: &Caller,
        args: crate::api::ThreadMergeBackArgs,
    ) -> SurfaceResult {
        if let Err(error) = self.authorize_thread_merge_back(caller, &args).await {
            return error.into();
        }
        let run_id = match args.source_point {
            crate::api::MergeBackSourcePoint::LatestStable => None,
            crate::api::MergeBackSourcePoint::Run { run_id } => Some(run_id),
            crate::api::MergeBackSourcePoint::Checkpoint { .. } => {
                return err(
                    ErrorCode::Unavailable,
                    "not_available",
                    "checkpoint merge-back is not available yet",
                );
            }
        };
        let command = crate::api::Command::MergeBack {
            machine: None,
            req_id: "mcp".into(),
            client_request_id: mcp_command_key(
                caller,
                "thread.merge_back",
                &args.client_request_id,
            ),
            thread_id: args
                .source_thread_id
                .unwrap_or_else(|| caller.thread_id.clone()),
            target_thread_id: args.target_thread_id,
            run_id,
        };
        command_surface(
            super::commands::handle_merge_back_for(
                self,
                command,
                Some(super::commands::CallerRun {
                    thread_id: caller.thread_id.clone(),
                    run_id: caller.run_id.clone(),
                    process_generation: caller.process_generation,
                }),
            )
            .await,
        )
    }

    async fn authorize_thread_resend(
        &self,
        caller: &Caller,
        args: &crate::api::ThreadResendArgs,
    ) -> Result<(), crate::api::SurfaceError> {
        // A thread on another machine is authorized there (its launch binding, or a full peer).
        match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
            Ok(Some(_)) => return Ok(()),
            Ok(None) => {}
            Err(SurfaceResult::Error { error }) => return Err(error),
            Err(_) => {
                return Err(SurfaceError::new(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "invalid host",
                    false,
                ));
            }
        }
        self.resend_target(caller, &args.thread_id)
            .map(|_| ())
            .map_err(refusal)
    }

    /// `thread.resend` (GOAT 2; GOAT 1 had no agent answer to a failed start, its resend was
    /// automatic and bounded: SelectRecoveryResends.ts:24-90 @ 916b5ccc1b2). Answers the target's
    /// "The engine could not start. Retry or drop?" on this machine, or with `host` on the
    /// machine that owns it.
    async fn thread_resend(
        &self,
        caller: &Caller,
        args: crate::api::ThreadResendArgs,
    ) -> SurfaceResult {
        match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
            Ok(Some(peer_host)) => {
                return crate::mcp::remote_dispatch::thread_resend_remote(
                    self, caller, &peer_host, args,
                )
                .await;
            }
            Ok(None) => {}
            Err(e) => return e,
        }
        if let Err(error) = self.resend_target(caller, &args.thread_id) {
            return *error;
        }
        // The caller's run must still be live while the answer is applied.
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let (card, ceiling) = match self.resend_target(caller, &args.thread_id) {
            Ok(target) => target,
            Err(error) => return *error,
        };
        self.apply_thread_resend(&card.id, args.choice, ceiling, self.caller_label(caller))
            .await
    }

    async fn authorize_thread_organize(
        &self,
        caller: &Caller,
        args: &goat2_contracts::ThreadOrganizeInput,
    ) -> Result<(), crate::api::SurfaceError> {
        // A thread on another machine is authorized there (its launch binding, or a full peer),
        // as for thread.interrupt and thread.send.
        match crate::mcp::remote_dispatch::resolve_target_host(
            self,
            args.host().map(|h| h.as_str()),
        ) {
            Ok(Some(_)) => return Ok(()),
            Ok(None) => {}
            Err(SurfaceResult::Error { error }) => return Err(error),
            Err(_) => {
                return Err(SurfaceError::new(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "invalid host",
                    false,
                ));
            }
        }
        self.organize_target(caller, args)
            .map(|_| ())
            .map_err(refusal)
    }

    /// v1 `goat_thread_organize` (apps/server/src/mcp/toolkits/thread/handlers.ts:452-491).
    /// Settling the caller during its turn arms an end-of-turn settle and answers
    /// `settlesWhenTurnEnds` (v1 ThreadManagementService.ts:1661-1673); other actions
    /// return the card's `appliedSeq` as `sequence`.
    async fn thread_organize(
        &self,
        caller: &Caller,
        args: goat2_contracts::ThreadOrganizeInput,
    ) -> SurfaceResult {
        use crate::thread_actions::OrganizeOp;
        use goat2_contracts::ThreadOrganizeInput as In;
        match crate::mcp::remote_dispatch::resolve_target_host(
            self,
            args.host().map(|h| h.as_str()),
        ) {
            Ok(Some(peer_host)) => {
                return crate::mcp::remote_dispatch::thread_organize_remote(
                    self, caller, &peer_host, args,
                )
                .await;
            }
            Ok(None) => {}
            Err(e) => return e,
        }
        let (id, own) = match self.organize_target(caller, &args) {
            Ok(target) => target,
            Err(error) => return *error,
        };
        let fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let outside_client = outside_client_for_caller(caller);
        if outside_client.is_some() {
            if let Err(error) = self.organize_target(caller, &args) {
                return *error;
            }
        } else if !own && let Err(error) = self.own_child_or_launch(caller, &id) {
            return *error;
        }
        // The caller's own actor takes this fence to end its run: waiting on that actor while
        // holding it would deadlock with a run that is ending. Its own thread's actions are
        // ordered by that actor instead (an end-of-turn settle checks the run there).
        let _fenced = if own {
            drop(fenced);
            None
        } else {
            Some(fenced)
        };
        let refused = |r: super::actor::Refusal| {
            let e = crate::api::command_error(r.code, r.message);
            SurfaceResult::err(e.code, e.reason, e.message, e.retryable)
        };
        let sequence =
            |card: &ThreadCard| SurfaceResult::ok(json!({ "sequence": card.applied_seq }));
        let op = match args {
            In::Settle { .. } if own => {
                match ask(self, &id, |tx| Msg::ArmSettleAfter {
                    run_id: caller.run_id.clone(),
                    reply: tx,
                })
                .await
                {
                    Ok(true) => return SurfaceResult::ok(json!({ "settlesWhenTurnEnds": true })),
                    // The actor knows nothing of the calling run (a later run already ended).
                    Ok(false) => {
                        return err(
                            ErrorCode::FailedPrecondition,
                            "run_not_active",
                            "the calling run is no longer the thread's latest run",
                        );
                    }
                    Err(r) => return refused(r),
                }
            }
            In::Settle { .. } => OrganizeOp::Settle {
                settled_at: None,
                expected_latest_run_id: None,
            },
            In::Unsettle { .. } => OrganizeOp::Unsettle,
            In::Snooze { snoozed_until, .. } => OrganizeOp::Snooze {
                snoozed_until: snoozed_until.0,
            },
            In::Unsnooze { .. } => OrganizeOp::Unsnooze,
            In::MarkUnread { .. } => {
                // Read state is the screens' own (lane F readState; lane C C5-2c).
                return err(
                    ErrorCode::FailedPrecondition,
                    "not_available",
                    "mark_unread is not available in this host build yet",
                );
            }
            other => {
                let archiving = matches!(other, In::Archive { .. });
                if let Some(ref client) = outside_client {
                    let Some(ceiling) = client.runtime_mode_ceiling() else {
                        return SurfaceResult::err(
                            ErrorCode::PermissionDenied,
                            "capability_denied",
                            "This tool changes the environment, and this MCP client was approved for read-only access.",
                            false,
                        );
                    };
                    let result = self.apply_outside_client_organize(&id, other, &ceiling);
                    if archiving && matches!(result, SurfaceResult::Ok { .. }) {
                        self.drop_resends_on_archive(&id, &self.caller_label(caller), ceiling)
                            .await;
                    }
                    return result;
                }
                let key = format!("mcp:{}:organize:{}", caller.thread_id, new_id("call"));
                let frame = match other {
                    In::Pin { .. } => crate::api::Command::PinThread {
                        machine: None,
                        req_id: key.clone(),
                        client_request_id: key,
                        thread_id: id.clone(),
                        order_key: None,
                    },
                    In::Unpin { .. } => crate::api::Command::UnpinThread {
                        machine: None,
                        req_id: key.clone(),
                        client_request_id: key,
                        thread_id: id.clone(),
                    },
                    In::Archive { .. } | In::Unarchive { .. } => {
                        crate::api::Command::ArchiveThread {
                            req_id: key.clone(),
                            client_request_id: key,
                            thread_id: id.clone(),
                            archived: matches!(other, In::Archive { .. }),
                            machine: None,
                        }
                    }
                    _ => unreachable!("handled above"),
                };
                return match super::commands::handle(self, frame).await {
                    Ok(_) => {
                        // The caller's own runtime mode bounds what it may discard.
                        if archiving
                            && let Some(ceiling) = self
                                .inner
                                .store
                                .card(&caller.thread_id)
                                .map(|c| c.engine.runtime_mode)
                        {
                            self.drop_resends_on_archive(&id, &self.caller_label(caller), ceiling)
                                .await;
                        }
                        match self.inner.store.card(&id) {
                            Some(card) => sequence(&card),
                            None => {
                                err(ErrorCode::NotFound, "thread_not_found", "thread not found")
                            }
                        }
                    }
                    Err(e) => SurfaceResult::err(e.code, e.reason, e.message, e.retryable),
                };
            }
        };
        let organized = if let Some(ref client) = outside_client {
            let Some(ceiling) = client.runtime_mode_ceiling() else {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "capability_denied",
                    "This tool changes the environment, and this MCP client was approved for read-only access.",
                    false,
                );
            };
            self.organize_with_ceiling(&id, op, ceiling).await
        } else {
            self.organize(&id, op).await
        };
        match organized {
            Ok(card) => sequence(&card),
            Err(r) => refused(r),
        }
    }

    /// v1 apps/server/src/mcp/toolkits/html/handlers.ts:26-50, 80-95 @916b5ccc1b2: the caller's
    /// own thread only; exactly one of html and path; a path only from a full-access thread
    /// (the host reads the file for the caller, so a supervised thread passes the HTML its
    /// provider already let it read).
    async fn html_list(&self, caller: &Caller, args: HtmlListArgs) -> SurfaceResult {
        if args.limit.is_some_and(|n| !(1..=100).contains(&n)) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_request",
                "limit must be between 1 and 100.",
            );
        }
        let assets = self.inner.assets.clone();
        let thread = caller.thread_id.clone();
        match tokio::task::spawn_blocking(move || {
            assets.list_html(&thread, args.cursor.as_deref(), args.limit.unwrap_or(20))
        })
        .await
        {
            Ok(Ok(pages)) => SurfaceResult::ok(pages),
            _ => SurfaceResult::err(
                ErrorCode::Internal,
                "orchestration_error",
                "The saved HTML pages could not be listed.",
                false,
            ),
        }
    }

    async fn html_render(&self, caller: &Caller, args: HtmlRenderArgs) -> SurfaceResult {
        let source = match (args.html, args.path) {
            (Some(html), None) => crate::html_render::Source::Html(html),
            (None, Some(path)) => {
                let full_access = self
                    .inner
                    .store
                    .card(&caller.thread_id)
                    .is_some_and(|card| {
                        card.engine.runtime_mode == goat2_contracts::RuntimeMode::FullAccess
                    });
                if !full_access {
                    return err(
                        ErrorCode::PermissionDenied,
                        "capability_denied",
                        "Pass html instead of path: only full-access threads may pass a path.",
                    );
                }
                crate::html_render::Source::Path(path)
            }
            _ => {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_request",
                    "Pass exactly one of html or path.",
                );
            }
        };
        // A run that already ended reads nothing (the fence below stays the real check; lane E).
        let active = self
            .runtime_of(&caller.thread_id)
            .and_then(|rt| rt.active_run);
        if active.as_ref() != Some(&caller.run_id) {
            return err(
                ErrorCode::FailedPrecondition,
                "no_active_run",
                "the calling run has ended, so nothing was written",
            );
        }
        // Path B live widget delta: stream inline fragment to connected subscribers under
        // `ContentStreamKind::WidgetHtml` so clients can paint while asset persistence finishes.
        let widget_stream_id = if let crate::html_render::Source::Html(ref html) = source {
            let stream_item_id = ItemId::new(format!("widget-{:016x}", rand::random::<u64>()));
            let limit = goat2_contracts::limits::WIDGET_STREAM_MAX_BYTES;
            let mut end = html.len().min(limit);
            while end > 0 && !html.is_char_boundary(end) {
                end -= 1;
            }
            self.stream_text(
                &caller.thread_id,
                &stream_item_id,
                goat2_contracts::ContentStreamKind::WidgetHtml,
                &html[..end],
            );
            Some(stream_item_id)
        } else {
            None
        };
        // Read and prepare outside the run lock: a slow or hung read must never hold up the
        // run's end (finish_run, Stop). Only the commit below holds it. At most
        // RENDERS_AT_ONCE pages are prepared at once (each can hold ~80 MiB while inlining),
        // and a call gives up after RENDER_DEADLINE (a read on a hung mount); the permit stays
        // with the blocking work until it really ends, so hung reads cannot pile up.
        let data_dir = self.inner.opts.data_dir.clone();
        let prepared = tokio::time::timeout(crate::html_render::RENDER_DEADLINE, async move {
            let permit = render_permits()
                .clone()
                .acquire_owned()
                .await
                .expect("render permits are never closed");
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                crate::html_render::render(source, Some(&data_dir))
            })
            .await
        })
        .await;
        let page = match prepared {
            Ok(Ok(Ok(page))) => page,
            Ok(Ok(Err(e))) => {
                if let Some(stream_item_id) = widget_stream_id {
                    self.stream_done(&caller.thread_id, &stream_item_id);
                }
                return e.into_result();
            }
            Ok(Err(e)) => {
                if let Some(stream_item_id) = widget_stream_id {
                    self.stream_done(&caller.thread_id, &stream_item_id);
                }
                return internal(e);
            }
            Err(_) => {
                if let Some(stream_item_id) = widget_stream_id {
                    self.stream_done(&caller.thread_id, &stream_item_id);
                }
                tracing::warn!(
                    "html.render gave up after {:?}: pages being prepared are slow or stuck",
                    crate::html_render::RENDER_DEADLINE
                );
                return SurfaceResult::err(
                    ErrorCode::Timeout,
                    "render_timeout",
                    "The page could not be prepared in time: GOAT is busy preparing other pages, or a file it reads is on a slow disk. Nothing was published; retry with the same clientRequestId.",
                    true,
                );
            }
        };
        // Commit only while the calling run is still active; the guard moves into the blocking
        // write, so a call dropped mid-write still holds the lock until the write ends and a call
        // dropped before it never writes.
        let fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => {
                if let Some(stream_item_id) = widget_stream_id {
                    self.stream_done(&caller.thread_id, &stream_item_id);
                }
                return *e;
            }
        };
        let assets = self.inner.assets.clone();
        let thread = caller.thread_id.clone();
        let mode = args.mode.unwrap_or_default();
        let published = tokio::task::spawn_blocking(move || {
            let _fenced = fenced;
            crate::html_render::keep(&assets, &thread, &page, &args.title, args.height, mode)
        })
        .await;
        if let Some(stream_item_id) = widget_stream_id {
            self.stream_done(&caller.thread_id, &stream_item_id);
        }
        match published {
            Ok(Ok(reference)) => {
                // Kept for an engine that replaces the result with a summary (Antigravity): its
                // row takes the page back by title and optional height (html_render/recover.rs).
                self.inner.html_renders.record(
                    &caller.thread_id,
                    &caller.run_id,
                    reference.clone(),
                );
                SurfaceResult::ok(json!({
                    "htmlRender": reference,
                    "message": crate::html_render::MESSAGE,
                }))
            }
            Ok(Err(e)) => e.into_result(),
            Err(e) => internal(e),
        }
    }

    async fn request_ask(&self, caller: &Caller, args: RequestAskArgs) -> SurfaceResult {
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let kind = match args.kind {
            AskKind::Question => RequestKind::Question,
            AskKind::Approval => RequestKind::Approval,
            AskKind::Decision => RequestKind::Decision,
        };
        if kind == RequestKind::Decision && args.options.len() < 2 {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "a decision needs at least two options",
            );
        }
        let summary = clamp_chars(&args.summary, NEEDS_YOU_SUMMARY_MAX_CHARS);
        let handoff = |request_id: &RequestId, state: &str| SurfaceResult::NeedsHuman {
            handoff: Handoff {
                handoff_id: request_id.to_string(),
                approval: None,
                kind: format!("{kind:?}").to_lowercase(),
                title: summary.clone(),
                state: state.to_owned(),
                expires_at: None,
                target_path: "request.ask".to_owned(),
            },
            next: None,
            cell_abort: None,
        };
        let expires_at = match args.expires_at.as_deref().map(crate::bot::asks::expiry) {
            Some(Err(message)) => {
                return err(ErrorCode::InvalidRequest, "invalid_params", message);
            }
            Some(Ok(at)) => Some(at),
            None => None,
        };
        // A key names the request: a retry, also after a restart, returns the same handoff.
        let request_id = match &args.client_request_id {
            Some(key) => RequestId::new(format!(
                "ask_{}",
                crate::util::stable_id(&[caller.thread_id.as_str(), "request.ask", key])
            )),
            None => RequestId::new(new_id("req")),
        };
        if args.client_request_id.is_some() {
            if self
                .inner
                .store
                .fold(&caller.thread_id)
                .is_some_and(|f| f.open_requests.iter().any(|r| r.request_id == request_id))
            {
                return handoff(&request_id, "open");
            }
            let seen = match self.whole_log(&caller.thread_id).await {
                Ok(lines) => lines.iter().any(
                    |l| matches!(&l.event, LogEvent::RequestOpened(r) if r.request_id == request_id),
                ),
                Err(e) => return *e,
            };
            if seen {
                return handoff(&request_id, "resolved");
            }
        }
        // Questions with choices: the waiting item goes into the timeline first, so the card
        // renders them (as for an engine's user_input_request), and the request points at it.
        let mut events = if kind == RequestKind::Question {
            let open = self
                .inner
                .store
                .fold(&caller.thread_id)
                .map(|fold| fold.open_requests)
                .unwrap_or_default();
            super::restart_recovery_helpers::supersede_message_questions(&open)
        } else {
            Vec::new()
        };
        let item_id = (!args.questions.is_empty()).then(|| {
            let item = crate::bot::asks::question_item(
                &caller.thread_id,
                &caller.run_id,
                &request_id,
                args.questions.clone(),
            );
            let id = item.id.clone();
            events.push(LogEvent::ItemCompleted(Box::new(
                goat2_contracts::ItemCompleted {
                    run_id: caller.run_id.clone(),
                    item,
                    engine_locator: None,
                    blob: None,
                },
            )));
            id
        });
        let opened = RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            computer_use_app: None,
            opened_at: None,
            request_id: request_id.clone(),
            // An agent's own ask is thread-level (runId null), like P2-E's decision asks: it stays
            // answerable after a restart, and it is no evidence that the current run reached the
            // engine (the call may come from an older turn the driver is still waiting out, or
            // land while start_turn has not answered).
            run_id: None,
            item_id,
            kind: kind.clone(),
            summary: summary.clone(),
            // `detail` is what the person needs to know to decide (v1 DecisionItem.context).
            context: args
                .detail
                .as_deref()
                .map(str::trim)
                .filter(|d| !d.is_empty())
                .map(|d| clamp_chars(d, goat2_contracts::limits::REQUEST_CONTEXT_MAX_CHARS)),
            options: (kind == RequestKind::Decision).then(|| args.options.clone()),
            recommended: if kind == RequestKind::Decision {
                args.recommended.clone()
            } else {
                None
            },
            item: None,
            // Typed (contracts step 3h-2, I-8): the agent's own ask, answered as an input.
            origin: Some(goat2_contracts::RequestOrigin::Agent),
            expires_at,
            secret: None,
            handoff: None,
            code_cell_approval: None,
        };
        events.push(LogEvent::RequestOpened(opened.clone()));
        if let Err(e) = self.append(&caller.thread_id, events) {
            return internal(e);
        }
        crate::bot::guards::child_reports_answered_by_thread(self, &caller.thread_id);
        // A worker's ask goes to the thread that started it first (O-1, v1 DecisionRouting).
        if caller.kind == ThreadKind::Worker {
            tokio::spawn(crate::bot::routing::opened(
                self.clone(),
                caller.thread_id.clone(),
                opened,
            ));
        }
        handoff(&request_id, "open")
    }

    async fn bot_notes_read(
        &self,
        caller: &Caller,
        args: crate::api::BotNotesReadArgs,
    ) -> SurfaceResult {
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        crate::bot::mcp::notes_read(self, caller, args).await
    }

    async fn bot_wait_until(
        &self,
        caller: &Caller,
        args: crate::api::BotWaitUntilArgs,
    ) -> SurfaceResult {
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        crate::bot::waits::wait_until(self, caller, args).await
    }
    async fn bot_list_waits(
        &self,
        caller: &Caller,
        args: crate::api::BotListWaitsArgs,
    ) -> SurfaceResult {
        crate::bot::waits::list_waits(self, caller, args)
    }
    async fn bot_cancel_wait(
        &self,
        caller: &Caller,
        args: crate::api::BotCancelWaitArgs,
    ) -> SurfaceResult {
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        crate::bot::waits::cancel_wait(self, caller, args)
    }

    async fn bot_proposals(
        &self,
        caller: &Caller,
        args: crate::api::BotProposalsArgs,
    ) -> SurfaceResult {
        if !self.options().bot_proposals_enabled {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "not_available",
                "bot proposals are disabled",
                false,
            );
        }
        if caller.kind != goat2_contracts::ThreadKind::Bot
            || crate::bot::registry::bot_of_thread(self, &caller.thread_id).is_none()
        {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "not_a_bot",
                "only bot threads can read proposals",
                false,
            );
        }
        match crate::bot::proposals::list_for_bot(self, caller, &args.client_request_id).await {
            Ok(value) => SurfaceResult::ok(serde_json::json!({"botProposals": value})),
            Err(e) => SurfaceResult::err(e.code, e.reason, e.message, e.retryable),
        }
    }
    async fn bot_propose(
        &self,
        caller: &Caller,
        args: crate::api::BotProposeArgs,
    ) -> SurfaceResult {
        if !self.options().bot_proposals_enabled {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "not_available",
                "bot proposals are disabled",
                false,
            );
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        crate::bot::proposals::propose(self, caller, args).await
    }

    async fn bot_notes_change(
        &self,
        caller: &Caller,
        args: crate::api::BotNotesChangeArgs,
    ) -> SurfaceResult {
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        crate::bot::mcp::notes_change(self, caller, args).await
    }

    async fn authorize_attachment_prepare_upload(
        &self,
        caller: &Caller,
        _: &crate::api::AttachmentPrepareUploadArgs,
    ) -> Result<(), SurfaceError> {
        attachment_target(self, caller, None)
            .map(|_| ())
            .map_err(|e| *e)
    }

    /// v1 `goat_attachment_prepare_upload` (toolkits/attachment/handlers.ts:131-143): the upload is
    /// the calling thread's, made by it. Its record keeps the caller-namespaced key, so the same
    /// key and arguments answer the same claim (after a restart too; a discarded one with
    /// `expiresAt` 0), other arguments are a conflict.
    async fn attachment_prepare_upload(
        &self,
        caller: &Caller,
        args: crate::api::AttachmentPrepareUploadArgs,
    ) -> SurfaceResult {
        use crate::assets::uploads::CreateError;
        if let Err(error) = attachment_target(self, caller, None) {
            return (*error).into();
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let thread = match attachment_target(self, caller, None) {
            Ok(thread) => thread,
            Err(error) => return (*error).into(),
        };
        let key = mcp_command_key(caller, "attachment.prepare_upload", &args.client_request_id);
        let uploads = self.inner.uploads.clone();
        let made = tokio::task::spawn_blocking(move || {
            uploads.create_for_caller(&thread, &thread, &key, args.upload)
        })
        .await;
        match made {
            Ok(Ok(url)) => match serde_json::to_value(url) {
                Ok(value) => SurfaceResult::ok(value),
                Err(e) => internal(e),
            },
            Ok(Err(CreateError::ThreadNotFound)) => err(
                ErrorCode::NotFound,
                "thread_not_found",
                "calling thread not found",
            ),
            Ok(Err(CreateError::Conflict)) => err(
                ErrorCode::Conflict,
                "idempotency_mismatch",
                "Key already used with different arguments",
            ),
            // Nothing was kept: a retry with the same key runs again.
            Ok(Err(CreateError::Storage)) | Err(_) => SurfaceResult::err(
                ErrorCode::Internal,
                "internal",
                "the upload could not be prepared",
                true,
            ),
        }
    }

    /// v1 `goat_attachment_pending_list` (handlers.ts:144-158): the caller's unsent uploads in its
    /// own thread, whether their bytes arrived, and no URL or token.
    async fn attachment_pending_list(
        &self,
        caller: &Caller,
        _: crate::api::AttachmentPendingListArgs,
    ) -> SurfaceResult {
        let uploads = self.inner.uploads.clone();
        let thread = caller.thread_id.clone();
        let pending =
            match tokio::task::spawn_blocking(move || uploads.pending(&thread, &thread)).await {
                Ok(pending) => pending,
                Err(e) => return internal(e),
            };
        let mut entries = Vec::with_capacity(pending.len());
        for upload in pending {
            let mut entry = match serde_json::to_value(&upload.metadata) {
                Ok(value) => value,
                Err(e) => return internal(e),
            };
            entry["attachmentId"] = json!(upload.attachment_id);
            entry["expiresAt"] = json!(upload.expires_at);
            entry["uploaded"] = json!(upload.uploaded);
            entries.push(entry);
        }
        SurfaceResult::ok(json!({ "uploads": entries }))
    }

    /// v1 `goat_attachment_discard` (handlers.ts:159-188): only the caller that prepared it; a
    /// failed removal leaves the record, so discarding again works.
    async fn attachment_discard(
        &self,
        caller: &Caller,
        args: crate::api::AttachmentDiscardArgs,
    ) -> SurfaceResult {
        use crate::assets::uploads::DiscardError;
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let thread = match attachment_target(self, caller, None) {
            Ok(thread) => thread,
            Err(error) => return (*error).into(),
        };
        let uploads = self.inner.uploads.clone();
        let id = args.attachment_id;
        let discarded =
            tokio::task::spawn_blocking(move || uploads.discard(&thread, &thread, &id)).await;
        let failed = |code, reason: &str, message: &str| err(code, reason, message);
        match discarded {
            Ok(Ok(())) => SurfaceResult::ok(json!({})),
            Ok(Err(DiscardError::NotFound)) => failed(
                ErrorCode::NotFound,
                "attachment_not_found",
                "This caller has no pending upload with that attachmentId.",
            ),
            // v1 handlers.ts:166-170.
            Ok(Err(DiscardError::NotOwner)) => failed(
                ErrorCode::PermissionDenied,
                "not_owner",
                "Only the caller that prepared a pending upload can discard it.",
            ),
            Ok(Err(DiscardError::Sent)) => failed(
                ErrorCode::FailedPrecondition,
                "already_sent",
                "The upload was sent to the thread; delivered attachments are never deleted.",
            ),
            Ok(Err(DiscardError::Swept)) => failed(
                ErrorCode::FailedPrecondition,
                "swept",
                "The upload was removed after a day unsent.",
            ),
            Ok(Err(DiscardError::Discarded)) => failed(
                ErrorCode::FailedPrecondition,
                "discarded",
                "The upload was already discarded.",
            ),
            // v1 handlers.ts:173-180.
            Ok(Err(DiscardError::Storage)) | Err(_) => SurfaceResult::err(
                ErrorCode::Internal,
                "attachment_remove_failed",
                "The pending upload could not be removed. Discard it again.",
                true,
            ),
        }
    }

    async fn authorize_thread_send_attachments(
        &self,
        caller: &Caller,
        args: &crate::api::ThreadSendAttachmentsArgs,
    ) -> Result<(), SurfaceError> {
        attachment_target(self, caller, args.thread_id.as_ref())
            .map(|_| ())
            .map_err(|e| *e)
    }

    /// v1 `goat_thread_send_attachments` (handlers.ts:189-245) through the person's send_input path
    /// (validation, binding and the command's dedupe are that path's), to the caller's own thread.
    async fn thread_send_attachments(
        &self,
        caller: &Caller,
        args: crate::api::ThreadSendAttachmentsArgs,
    ) -> SurfaceResult {
        if let Err(error) = attachment_target(self, caller, args.thread_id.as_ref()) {
            return (*error).into();
        }
        let fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let thread = match attachment_target(self, caller, args.thread_id.as_ref()) {
            Ok(thread) => thread,
            Err(error) => return (*error).into(),
        };
        // The send goes to the caller's own actor, which takes this fence to end its run: waiting
        // on that actor while holding it could deadlock with a run that is ending. The actor checks
        // the calling run when it admits the input instead (CallerRun, as merge_back does).
        drop(fenced);
        let command = crate::api::Command::SendInput {
            context_records: None,
            req_id: "mcp".into(),
            client_request_id: mcp_command_key(
                caller,
                "thread.send_attachments",
                &args.client_request_id,
            ),
            thread_id: thread.clone(),
            machine: None,
            text: args.message.unwrap_or_default(),
            // v1 steer_when_ready (handlers.ts:215): into the running turn, or the next one.
            mode: goat2_contracts::InputMode::Steer,
            attachments: Some(args.attachments.into_iter().map(Into::into).collect()),
            workspace_strategy: None,
            model_override: None,
        };
        let reply = super::commands::handle_merge_back_for(
            self,
            command,
            Some(super::commands::CallerRun {
                thread_id: caller.thread_id.clone(),
                run_id: caller.run_id.clone(),
                process_generation: caller.process_generation,
            }),
        )
        .await;
        match reply {
            Ok(value) => SurfaceResult::ok(json!({
                "threadId": value.thread_id.unwrap_or(thread),
                "inputId": value.input_id,
                "runId": value.run_id,
            })),
            Err(error) => command_surface(Err(error)),
        }
    }

    async fn mcp_host_status(
        &self,
        _caller: &Caller,
        args: crate::api::HostStatusArgs,
    ) -> SurfaceResult {
        crate::mcp::host_status::execute(self, args).await
    }

    async fn mcp_host_diagnostics(
        &self,
        _caller: &Caller,
        args: crate::api::HostDiagnosticsArgs,
    ) -> SurfaceResult {
        match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
            Ok(Some(peer_host)) => {
                return err(
                    ErrorCode::Unavailable,
                    "not_supported",
                    format!("Remote host.diagnostics on host '{peer_host}' is not available yet"),
                );
            }
            Ok(None) => {}
            Err(e) => return e,
        }
        let log_limit = match args.log_limit {
            Some(limit) if !(1..=crate::diagnostics::DEFAULT_RING_CAPACITY).contains(&limit) => {
                return SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    format!(
                        "logLimit must be between 1 and {} (got {limit})",
                        crate::diagnostics::DEFAULT_RING_CAPACITY
                    ),
                    false,
                );
            }
            Some(limit) => limit,
            None => 100,
        };
        if args
            .log_category
            .as_deref()
            .is_some_and(|category| category.trim().is_empty())
        {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "logCategory must be a non-empty string when provided",
                false,
            );
        }
        let opts = crate::diagnostics::HostDiagnosticsOptions {
            include_logs: args.include_logs.unwrap_or(true),
            log_limit,
            min_log_level: args.min_log_level,
            log_category: args.log_category,
            rescan_strays: args.rescan_strays.unwrap_or(false),
            rescan_storage: args.rescan_storage.unwrap_or(false),
        };
        let Some(snapshot) = crate::api::WsHost::diagnostics_snapshot(self, opts).await else {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "diagnostics_unavailable",
                "Host diagnostics are not available on this host",
                false,
            );
        };
        match serde_json::to_value(&snapshot) {
            Ok(val) => SurfaceResult::ok(val),
            Err(_) => SurfaceResult::err(
                ErrorCode::Internal,
                "serialization_failed",
                "failed to serialize host diagnostics snapshot",
                false,
            ),
        }
    }

    async fn authorize_queued_run_start(
        &self,
        caller: &Caller,
        args: &QueuedRunStartArgs,
    ) -> Result<(), SurfaceError> {
        self.own_child(caller, &args.thread_id)
            .map(|_| ())
            .map_err(refusal)
    }

    async fn queued_run_start(&self, caller: &Caller, args: QueuedRunStartArgs) -> SurfaceResult {
        match self.own_child(caller, &args.thread_id) {
            Ok(_) => self.probe_queued_start_plan(&args.thread_id).await,
            Err(e) => return *e,
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let card = match self.own_child(caller, &args.thread_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        match self
            .start_queued_input_after_probe(&card.id, &args.queued_run_id)
            .await
        {
            Ok(started) => SurfaceResult::ok(json!({
                "accepted": true,
                "threadId": card.id,
                "queuedRunId": args.queued_run_id,
                "runId": started.run_id,
            })),
            Err(r) => {
                let e = crate::api::command_error(r.code, r.message);
                SurfaceResult::err(e.code, e.reason, e.message, e.retryable)
            }
        }
    }

    /// `handoff.create` / `request_secret` (`goat_handoff_create`): opens a value-free secret
    /// request card (`RequestOpened` kind `secret`) in the caller's thread, or reports the
    /// status of an existing card named by `clientRequestId`. No secret value is ever stored in
    /// the log or returned here.
    async fn handoff_create(&self, caller: &Caller, args: RequestSecretInput) -> SurfaceResult {
        if outside_client_for_caller(caller).is_none()
            && !crate::bot::capabilities::effective_thread_capabilities(self, &caller.thread_id)
                .personal_vaults
        {
            return err(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This thread cannot access personal vaults.",
            );
        }
        // Cross-field checks from GOAT v1 `SecretRequestTool.ts:56-73`.
        if args.wait == Some(false) && args.client_request_id.is_none() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "Pass clientRequestId with wait:false; call again with the same id to collect the answer.",
            );
        }
        let origin = match args.origin.as_deref() {
            None => None,
            Some(raw) => match crate::secrets::normalize_secret_origin(raw) {
                Some(normalized) => Some(normalized),
                None => {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "origin must be an http(s) URL or origin.",
                    );
                }
            },
        };
        if matches!(
            args.kind,
            Some(SecretRequestKindKnown::Login | SecretRequestKindKnown::Card)
        ) && origin.is_none()
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "A login or card request requires an http(s) origin.",
            );
        }
        if origin.is_some() && args.delivery == Some(RequestSecretDelivery::File) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "A sign-in secret goes to the browser page, not a file. Drop origin or delivery.",
            );
        }

        let mut secret_rx = self.subscribe_secret_events();
        let fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };

        let request_id = match &args.client_request_id {
            Some(key) => RequestId::new(format!(
                "sec_{}",
                crate::util::stable_id(&[caller.thread_id.as_str(), "handoff.create", key])
            )),
            None => RequestId::new(new_id("sec")),
        };
        let summary = clamp_chars(&args.label, NEEDS_YOU_SUMMARY_MAX_CHARS);
        let context = clamp_chars(&args.reason, REQUEST_CONTEXT_MAX_CHARS);
        let secret_kind = match args.kind {
            Some(SecretRequestKindKnown::Login) => SecretRequestKind::Login,
            Some(SecretRequestKindKnown::Card) => SecretRequestKind::Card,
            Some(SecretRequestKindKnown::Code) => SecretRequestKind::Code,
            Some(SecretRequestKindKnown::Secret) | None => SecretRequestKind::Secret,
        };
        let delivery = match args.delivery {
            Some(RequestSecretDelivery::File) => Some(SecretDelivery::File),
            Some(RequestSecretDelivery::SecretRef) | None => None,
        };
        let expected_secret = RequestSecret {
            kind: secret_kind,
            label: args.label,
            reason: args.reason,
            placeholder: args.placeholder,
            delivery: delivery.clone(),
            site_origin: origin,
        };
        let handoff =
            |id: &RequestId, title: String, expires_at: Option<String>| SurfaceResult::NeedsHuman {
                handoff: Handoff {
                    handoff_id: id.to_string(),
                    approval: None,
                    kind: "secret".to_owned(),
                    title,
                    state: "open".to_owned(),
                    expires_at,
                    target_path: "handoff.create".to_owned(),
                },
                next: Some(NextCall {
                    after: "input".to_owned(),
                    path: "handoff.create".to_owned(),
                    args: None,
                }),
                cell_abort: None,
            };

        let mut owns_card = false;
        let mut opened_card: Option<RequestOpened> = None;
        if args.client_request_id.is_some() {
            if let Some(open) = self.inner.store.fold(&caller.thread_id).and_then(|f| {
                f.open_requests
                    .into_iter()
                    .find(|r| r.request_id == request_id)
            }) {
                if open.secret.as_ref() != Some(&expected_secret) {
                    return err(
                        ErrorCode::Conflict,
                        "idempotency_mismatch",
                        "Key already used with different arguments",
                    );
                }
                if super::secret_ledger::is_expired_at(&open, self.secret_now_ms()) {
                    drop(fenced);
                    super::secret_ledger::close_secret_request_if_open(
                        self,
                        &caller.thread_id,
                        &request_id,
                        RequestOutcome::Expired,
                    );
                    let outcome = match self
                        .resolved_secret_outcome(&caller.thread_id, &request_id)
                        .await
                    {
                        Ok(Some(RequestOutcome::Saved)) => {
                            self.wait_for_secret_answer_confirm(
                                &caller.thread_id,
                                &request_id,
                                &mut secret_rx,
                            )
                            .await;
                            RequestOutcome::Saved
                        }
                        Ok(Some(outcome)) => outcome,
                        Ok(None) => RequestOutcome::Expired,
                        Err(e) => return *e,
                    };
                    return self
                        .finish_secret_handoff(caller, &request_id, delivery, &outcome)
                        .await;
                }
                if args.wait == Some(false) {
                    return handoff(&open.request_id, open.summary, open.expires_at);
                }
                opened_card = Some(open);
            } else {
                let lines = match self.whole_log(&caller.thread_id).await {
                    Ok(lines) => lines,
                    Err(e) => return *e,
                };
                let original = lines.iter().rev().find_map(|l| match &l.event {
                    LogEvent::RequestOpened(r) if r.request_id == request_id => Some(r),
                    _ => None,
                });
                if let Some(opened) = original
                    && opened.secret.as_ref() != Some(&expected_secret)
                {
                    return err(
                        ErrorCode::Conflict,
                        "idempotency_mismatch",
                        "Key already used with different arguments",
                    );
                }
                if let Some(resolved) = lines.iter().rev().find_map(|l| match &l.event {
                    LogEvent::RequestResolved(r) if r.request_id == request_id => Some(r),
                    _ => None,
                }) {
                    if original.is_none() {
                        return err(
                            ErrorCode::Conflict,
                            "idempotency_mismatch",
                            "Key already used with different arguments",
                        );
                    }
                    drop(fenced);
                    if resolved.outcome == RequestOutcome::Saved {
                        self.wait_for_secret_answer_confirm(
                            &caller.thread_id,
                            &request_id,
                            &mut secret_rx,
                        )
                        .await;
                    }
                    return self
                        .finish_secret_handoff(caller, &request_id, delivery, &resolved.outcome)
                        .await;
                }
            }
        }

        let timeout_ms = args
            .timeout_ms
            .unwrap_or(REQUEST_SECRET_DEFAULT_TIMEOUT_MS)
            .min(goat2_contracts::REQUEST_SECRET_MAX_TIMEOUT_MS);
        let opened = match opened_card {
            Some(existing) => existing,
            None => {
                let expires_at = chrono::DateTime::from_timestamp_millis(
                    self.secret_now_ms() + timeout_ms as i64,
                )
                .unwrap_or_else(chrono::Utc::now)
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
                let opened = RequestOpened {
                    response_mode: None,
                    restart_questions: None,
                    resumed_after_restart: None,
                    computer_use_app: None,
                    opened_at: None,
                    request_id: request_id.clone(),
                    // Agent-initiated request: thread-level (`runId` null), like `request.ask`, so
                    // it does not mark `active_run_reached_engine` on a racing MCP call.
                    run_id: None,
                    item_id: None,
                    kind: RequestKind::Secret,
                    summary: summary.clone(),
                    context: Some(context),
                    options: None,
                    recommended: None,
                    item: None,
                    origin: Some(RequestOrigin::Agent),
                    expires_at: Some(expires_at),
                    secret: Some(expected_secret),
                    handoff: None,
                    code_cell_approval: None,
                };
                if let Err(e) = self.append(
                    &caller.thread_id,
                    vec![LogEvent::RequestOpened(opened.clone())],
                ) {
                    return internal(e);
                }
                owns_card = true;
                opened
            }
        };
        drop(fenced);

        if args.wait == Some(false) {
            return handoff(&opened.request_id, opened.summary, opened.expires_at);
        }

        // Wait event-driven for the person's answer, withdrawal, expiry, or run end (v1
        // `SecretRequestTool.ts:194-230`), with zero polling or sleeps.
        let _parked = self.park_caller(caller);
        let mut close_on_drop = CloseSecretOnDrop {
            host: self,
            thread_id: &caller.thread_id,
            request_id: &request_id,
            armed: owns_card,
        };
        let wait_ms =
            match super::secret_ledger::remaining_until_expiry_ms(&opened, self.secret_now_ms()) {
                Some(remaining) => timeout_ms.min(remaining),
                None => timeout_ms,
            };
        let wait_result = tokio::time::timeout(std::time::Duration::from_millis(wait_ms), async {
            loop {
                if let Some(outcome) = self
                    .resolved_secret_outcome(&caller.thread_id, &request_id)
                    .await?
                {
                    if outcome == RequestOutcome::Saved
                        && self.has_in_flight_secret_answer(&caller.thread_id, &request_id)
                    {
                        // Wait for `SecretRequests::answer` to clear `unconfirmed` and drop its
                        // in-flight guard before handing out `saved_ref` / `save_to_file`.
                    } else {
                        return Ok::<RequestOutcome, Box<SurfaceResult>>(outcome);
                    }
                } else if self.is_shutting_down() || !self.is_caller_run_active(caller) {
                    super::secret_ledger::close_secret_request_if_open(
                        self,
                        &caller.thread_id,
                        &request_id,
                        RequestOutcome::Cancel,
                    );
                    return Ok(RequestOutcome::Cancel);
                } else if super::secret_ledger::is_expired_at(&opened, self.secret_now_ms()) {
                    super::secret_ledger::close_secret_request_if_open(
                        self,
                        &caller.thread_id,
                        &request_id,
                        RequestOutcome::Expired,
                    );
                    return Ok(RequestOutcome::Expired);
                }
                match secret_rx.recv().await {
                    Ok(Some(tid)) if tid == caller.thread_id => {}
                    Ok(Some(_)) => {}
                    Ok(None) | Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        super::secret_ledger::close_secret_request_if_open(
                            self,
                            &caller.thread_id,
                            &request_id,
                            RequestOutcome::Cancel,
                        );
                        return Ok(RequestOutcome::Cancel);
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                }
            }
        })
        .await;

        let outcome = match wait_result {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(e)) => {
                close_on_drop.armed = false;
                return *e;
            }
            Err(_elapsed) => {
                if owns_card || super::secret_ledger::is_expired_at(&opened, self.secret_now_ms()) {
                    super::secret_ledger::close_secret_request_if_open(
                        self,
                        &caller.thread_id,
                        &request_id,
                        RequestOutcome::Expired,
                    );
                }
                match self
                    .resolved_secret_outcome(&caller.thread_id, &request_id)
                    .await
                {
                    Ok(Some(RequestOutcome::Saved)) => {
                        self.wait_for_secret_answer_confirm(
                            &caller.thread_id,
                            &request_id,
                            &mut secret_rx,
                        )
                        .await;
                        RequestOutcome::Saved
                    }
                    Ok(Some(outcome)) => outcome,
                    _ => RequestOutcome::Expired,
                }
            }
        };
        close_on_drop.armed = false;
        self.finish_secret_handoff(caller, &request_id, delivery, &outcome)
            .await
    }

    /// `handoff.withdraw` / `goat_handoff_withdraw` (v1 `Handoffs.withdraw`,
    /// `openHandoffEnds.ts:22-27`): withdraws an open request this thread asked for, leaving
    /// browser/computer-use handoffs and already-resolved requests untouched.
    async fn handoff_withdraw(&self, caller: &Caller, args: HandoffWithdrawArgs) -> SurfaceResult {
        let handoff_id = args.handoff_id.trim();
        if handoff_id.is_empty() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "handoffId is blank",
            );
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let request_id = RequestId::new(handoff_id);
        let check_withdrawable = |req: &RequestOpened| -> Result<&'static str, Box<SurfaceResult>> {
            if req.kind == RequestKind::Handoff {
                return Err(Box::new(err(
                    ErrorCode::InvalidRequest,
                    "invalid_request",
                    "Computer use and browser tab requests keep their own flows and cannot be withdrawn here.",
                )));
            }
            let allowed_kind = matches!(
                req.kind,
                RequestKind::Secret
                    | RequestKind::Approval
                    | RequestKind::Question
                    | RequestKind::Decision
            );
            let allowed_origin = req.origin.is_none() || req.origin == Some(RequestOrigin::Agent);
            if !allowed_kind || !allowed_origin || req.run_id.is_some() || req.item_id.is_some() {
                return Err(Box::new(err(
                    ErrorCode::InvalidRequest,
                    "invalid_request",
                    "Only an open request this thread asked for can be withdrawn here.",
                )));
            }
            Ok(match req.kind {
                RequestKind::Secret => "handoff.create",
                _ => "request.ask",
            })
        };

        if let Some(open) = self.inner.store.fold(&caller.thread_id).and_then(|f| {
            f.open_requests
                .into_iter()
                .find(|r| r.request_id == request_id)
        }) {
            let target_path = match check_withdrawable(&open) {
                Ok(path) => path,
                Err(refused) => return *refused,
            };
            let resolved = RequestResolved {
                request_id: open.request_id.clone(),
                outcome: RequestOutcome::Withdrawn,
                option_id: None,
                text: Some("Withdrawn by the agent.".to_owned()),
                answers: None,
            };
            if let Err(e) =
                self.append(&caller.thread_id, vec![LogEvent::RequestResolved(resolved)])
            {
                return internal(e);
            }
            return SurfaceResult::ok(json!({
                "handoff": {
                    "handoffId": open.request_id,
                    "kind": open.kind.as_str(),
                    "title": open.summary,
                    "state": "cancelled",
                    "targetPath": target_path,
                }
            }));
        }

        let lines = match self.whole_log(&caller.thread_id).await {
            Ok(lines) => lines,
            Err(e) => return *e,
        };
        if let Some(opened) = lines.iter().rev().find_map(|l| match &l.event {
            LogEvent::RequestOpened(r) if r.request_id == request_id => Some(r),
            _ => None,
        }) {
            if let Err(refused) = check_withdrawable(opened) {
                return *refused;
            }
            return err(
                ErrorCode::Conflict,
                "conflict",
                "This handoff was already resolved and cannot be withdrawn.",
            );
        }

        err(
            ErrorCode::NotFound,
            "not_found",
            "No handoff with that handoffId exists in this thread.",
        )
    }

    async fn decision_list(
        &self,
        caller: &Caller,
        args: crate::bot::decisions::DecisionListArgs,
    ) -> SurfaceResult {
        crate::bot::decisions::list(self, caller, args).await
    }

    async fn decision_read(
        &self,
        caller: &Caller,
        args: crate::bot::decisions::DecisionReadArgs,
    ) -> SurfaceResult {
        crate::bot::decisions::read(self, caller, args).await
    }

    async fn decision_answer(
        &self,
        caller: &Caller,
        args: goat2_contracts::DecisionAnswerInput,
    ) -> SurfaceResult {
        // A worker this thread launched on another machine is answered there; no fence is held
        // across the network (the caller's run is checked live before the call, as for a remote
        // send).
        match crate::mcp::remote_dispatch::decision_machine(
            self,
            caller,
            &args.id,
            args.host.as_deref(),
        ) {
            Err(e) => return e,
            Ok(Some(machine)) => {
                return crate::mcp::remote_dispatch::decision_answer_remote(
                    self, caller, &machine, args,
                )
                .await;
            }
            Ok(None) => {}
        }
        // Fenced like every MCP write: an answer from a run that has already ended is refused,
        // and the run cannot end while the answer is being committed.
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        crate::bot::decisions::answer(self, caller, args).await
    }

    async fn decision_escalate(
        &self,
        caller: &Caller,
        args: goat2_contracts::DecisionEscalateInput,
    ) -> SurfaceResult {
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        crate::bot::decisions::escalate(self, caller, args).await
    }

    #[allow(clippy::result_large_err)] // reason: the error is the SurfaceResult handed back to the MCP caller unchanged
    async fn authorize_control_write(
        &self,
        caller: &Caller,
        path: &str,
        target: Option<&str>,
    ) -> Result<(), SurfaceResult> {
        Host::authorize_control_write(self, caller, path, target).await
    }

    #[allow(clippy::result_large_err)] // reason: the error is the SurfaceResult handed back to the MCP caller unchanged
    async fn precheck_appearance_write(
        &self,
        _caller: &Caller,
        path: &str,
        args: &serde_json::Value,
    ) -> Result<(), SurfaceResult> {
        crate::appearance::mcp::precheck(self, path, args)
    }

    #[allow(clippy::result_large_err)] // reason: the error is the SurfaceResult handed back to the MCP caller unchanged
    async fn precheck_control_extended_write(
        &self,
        _caller: &Caller,
        path: &str,
        args: &serde_json::Value,
    ) -> Result<(), SurfaceResult> {
        crate::mcp::control_extended::precheck_write(self, path, args)
    }

    #[allow(clippy::result_large_err)] // reason: the error is the SurfaceResult handed back to the MCP caller unchanged
    async fn authorize_extra_write(
        &self,
        caller: &Caller,
        path: &str,
        args: &serde_json::Value,
    ) -> Result<(), SurfaceResult> {
        crate::mcp::extra_dispatch::authorize_extra_write(self, caller, path, args).await
    }

    async fn environment_settings_read(
        &self,
        caller: &Caller,
        args: crate::api::EnvironmentSettingsReadArgs,
    ) -> SurfaceResult {
        crate::control::settings::read(self, caller, args).await
    }

    async fn environment_settings_update(
        &self,
        caller: &Caller,
        args: crate::api::EnvironmentSettingsUpdateArgs,
    ) -> SurfaceResult {
        crate::control::settings::update(self, caller, args).await
    }

    async fn environment_usage(
        &self,
        _caller: &Caller,
        args: crate::api::EnvironmentUsageArgs,
    ) -> SurfaceResult {
        use crate::pen_links::PeerStatusError;
        use crate::providers::usage_ledger::fleet::{
            FleetHostUsageEntry, FleetUsageReachability, build_fleet_rollup,
        };

        if args.fleet == Some(true) && args.host.is_some() {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_arguments",
                "fleet cannot be combined with host",
                false,
            );
        }

        fn select_bucket(
            snapshot: &goat2_contracts::UsageLedgerSnapshot,
            window: goat2_contracts::UsageLedgerWindow,
        ) -> goat2_contracts::UsageLedgerBucket {
            match window {
                goat2_contracts::UsageLedgerWindow::Today => snapshot.today.clone(),
                goat2_contracts::UsageLedgerWindow::Week7d => snapshot.week_7d.clone(),
                goat2_contracts::UsageLedgerWindow::Month30d => snapshot.month_30d.clone(),
                goat2_contracts::UsageLedgerWindow::Quarter90d => {
                    snapshot.quarter_90d.clone().unwrap_or_else(|| {
                        crate::providers::usage_ledger::empty_wire_bucket(
                            goat2_contracts::UsageLedgerWindow::Quarter90d,
                        )
                    })
                }
                goat2_contracts::UsageLedgerWindow::All => snapshot.all.clone(),
            }
        }

        fn snapshot_response(
            snapshot: &goat2_contracts::UsageLedgerSnapshot,
            window: Option<goat2_contracts::UsageLedgerWindow>,
        ) -> SurfaceResult {
            let payload = match window {
                Some(w) => serde_json::json!({
                    "generatedAt": snapshot.generated_at,
                    "window": w,
                    "bucket": select_bucket(snapshot, w),
                }),
                None => match serde_json::to_value(snapshot) {
                    Ok(v) => v,
                    Err(_) => {
                        return SurfaceResult::err(
                            ErrorCode::Internal,
                            "serialization_failed",
                            "failed to serialize usage ledger snapshot",
                            false,
                        );
                    }
                },
            };
            SurfaceResult::ok(payload)
        }

        // Targeted single remote host query over Pen 2.
        if let Some(target_raw) = args.host.as_deref() {
            let target = target_raw.trim();
            if target.is_empty()
                || target.encode_utf16().count() > 256
                || target.chars().any(char::is_control)
            {
                return SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_arguments",
                    "host must be a non-empty machine identifier",
                    false,
                );
            }
            let local_machine = crate::api::WsHost::this_machine(self);
            if target.eq_ignore_ascii_case("local")
                || local_machine.as_ref().is_some_and(|m| m.node_id == target)
            {
                let snapshot = self
                    .inner
                    .usage_ledger
                    .query(args.refresh.unwrap_or(false))
                    .await;
                return snapshot_response(&snapshot, args.window);
            }
            let links = self.inner.pen_links.lock().expect("pen links").clone();
            let Some(links) = links else {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "remote_hosts_unavailable",
                    "Remote machines over Pen 2 are not available on this host",
                    false,
                );
            };
            let (pen_node_id, device_id) = match links.resolve_host_target(target) {
                Ok(resolved) => resolved,
                Err(PeerStatusError::NotFound) => {
                    return SurfaceResult::err(
                        ErrorCode::NotFound,
                        "machine_not_found",
                        "No authorized remote machine matches the requested host",
                        false,
                    );
                }
                Err(PeerStatusError::Ambiguous) => {
                    return SurfaceResult::err(
                        ErrorCode::InvalidRequest,
                        "ambiguous_host",
                        "More than one remote machine matches that name; pass the device id",
                        false,
                    );
                }
                Err(_) => {
                    return SurfaceResult::err(
                        ErrorCode::Unavailable,
                        "remote_hosts_unavailable",
                        "Remote host lookup failed",
                        true,
                    );
                }
            };
            return match links
                .fetch_host_usage_for_member_with_refresh(
                    &pen_node_id,
                    &device_id,
                    args.refresh.unwrap_or(false),
                )
                .await
            {
                Ok(remote) => snapshot_response(&remote.snapshot, args.window),
                Err(PeerStatusError::IdentityMismatch) => SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "machine_identity_mismatch",
                    "Remote machine failed Pen 2 identity verification",
                    false,
                ),
                Err(PeerStatusError::NotFound) => SurfaceResult::err(
                    ErrorCode::NotFound,
                    "machine_not_found",
                    "Remote machine is no longer a member of this mesh",
                    false,
                ),
                Err(PeerStatusError::VersionMismatch | PeerStatusError::Unsupported(_)) => {
                    SurfaceResult::err(
                        ErrorCode::Unavailable,
                        "remote_usage_unsupported",
                        "Remote machine does not support usage ledger RPC",
                        false,
                    )
                }
                Err(PeerStatusError::Unreachable(msg)) => {
                    SurfaceResult::err(ErrorCode::Unavailable, "remote_host_unreachable", msg, true)
                }
                Err(PeerStatusError::Ambiguous) => SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "ambiguous_host",
                    "Ambiguous remote host",
                    false,
                ),
            };
        }

        let local_snapshot = self
            .inner
            .usage_ledger
            .query(args.refresh.unwrap_or(false))
            .await;

        if args.fleet != Some(true) {
            return snapshot_response(&local_snapshot, args.window);
        }

        // Pen fleet multi-host usage rollup: local + bounded concurrent Pen 2 peer fan-out.
        const MAX_FANOUT_CONCURRENCY: usize = 8;
        const MAX_FANOUT_REMOTES: usize = 32;
        const FANOUT_TOTAL_BUDGET: std::time::Duration = std::time::Duration::from_secs(8);

        let local_machine =
            crate::api::WsHost::this_machine(self).unwrap_or_else(|| goat2_contracts::MachineRef {
                node_id: "local".to_owned(),
                name: goat2_fleet::label::machine_label(),
            });
        let local_entry = FleetHostUsageEntry {
            host: None,
            machine: local_machine.clone(),
            reachability: FleetUsageReachability::Reachable,
            error: None,
            generated_at: Some(local_snapshot.generated_at.clone()),
            bucket: args.window.map(|w| select_bucket(&local_snapshot, w)),
            snapshot: args.window.is_none().then_some(local_snapshot.clone()),
        };

        let mut host_entries = vec![local_entry];
        let mut omitted_hosts: usize = 0;

        let pen_links = self.inner.pen_links.lock().expect("pen links").clone();
        if let Some(links) = pen_links {
            let mut members: Vec<(String, String, String)> = links
                .bound_members()
                .into_iter()
                .filter(|(_, device_id, _)| local_machine.node_id != *device_id)
                .collect();
            if members.len() > MAX_FANOUT_REMOTES {
                omitted_hosts = members.len() - MAX_FANOUT_REMOTES;
                members.truncate(MAX_FANOUT_REMOTES);
            }
            let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_FANOUT_CONCURRENCY));
            let deadline = tokio::time::Instant::now() + FANOUT_TOTAL_BUDGET;
            let mut futures = Vec::with_capacity(members.len());
            let refresh_peers = args.refresh.unwrap_or(false);
            for (pen_node_id, device_id, name) in members {
                let links = links.clone();
                let sem = sem.clone();
                futures.push(async move {
                    let res = match tokio::time::timeout_at(deadline, sem.acquire_owned()).await {
                        Ok(Ok(_permit)) => match tokio::time::timeout_at(
                            deadline,
                            links.fetch_host_usage_for_member_with_refresh(
                                &pen_node_id,
                                &device_id,
                                refresh_peers,
                            ),
                        )
                        .await
                        {
                            Ok(res) => res,
                            Err(_) => Err(PeerStatusError::Unreachable(
                                "environment.usage fleet fan-out budget exceeded".into(),
                            )),
                        },
                        _ => Err(PeerStatusError::Unreachable(
                            "environment.usage fleet fan-out budget exceeded".into(),
                        )),
                    };
                    (device_id, name, res)
                });
            }
            let results = futures_util::future::join_all(futures).await;
            for (device_id, name, res) in results {
                let fallback_machine = goat2_contracts::MachineRef {
                    node_id: device_id.clone(),
                    name,
                };
                let entry = match res {
                    Ok(remote) => FleetHostUsageEntry {
                        host: Some(device_id),
                        machine: remote.machine,
                        reachability: FleetUsageReachability::Reachable,
                        error: None,
                        generated_at: Some(remote.snapshot.generated_at.clone()),
                        bucket: args.window.map(|w| select_bucket(&remote.snapshot, w)),
                        snapshot: args.window.is_none().then_some(remote.snapshot),
                    },
                    Err(PeerStatusError::VersionMismatch) => FleetHostUsageEntry {
                        host: Some(device_id),
                        machine: fallback_machine,
                        reachability: FleetUsageReachability::Unsupported,
                        error: Some("incompatible mesh protocol version".into()),
                        generated_at: None,
                        bucket: None,
                        snapshot: None,
                    },
                    Err(PeerStatusError::Unsupported(msg)) => FleetHostUsageEntry {
                        host: Some(device_id),
                        machine: fallback_machine,
                        reachability: FleetUsageReachability::Unsupported,
                        error: Some(msg),
                        generated_at: None,
                        bucket: None,
                        snapshot: None,
                    },
                    Err(PeerStatusError::IdentityMismatch) => FleetHostUsageEntry {
                        host: Some(device_id),
                        machine: fallback_machine,
                        reachability: FleetUsageReachability::Unreachable,
                        error: Some("remote machine failed Pen 2 identity verification".into()),
                        generated_at: None,
                        bucket: None,
                        snapshot: None,
                    },
                    Err(PeerStatusError::Unreachable(msg)) => FleetHostUsageEntry {
                        host: Some(device_id),
                        machine: fallback_machine,
                        reachability: FleetUsageReachability::Unreachable,
                        error: Some(msg),
                        generated_at: None,
                        bucket: None,
                        snapshot: None,
                    },
                    Err(PeerStatusError::NotFound | PeerStatusError::Ambiguous) => continue,
                };
                host_entries.push(entry);
            }
        }

        let rollup = build_fleet_rollup(
            local_snapshot.generated_at,
            args.window,
            host_entries,
            omitted_hosts,
        );
        match serde_json::to_value(&rollup) {
            Ok(v) => SurfaceResult::ok(v),
            Err(_) => SurfaceResult::err(
                ErrorCode::Internal,
                "serialization_failed",
                "failed to serialize fleet usage rollup",
                false,
            ),
        }
    }

    async fn provider_set_enabled(
        &self,
        caller: &Caller,
        args: crate::api::ProviderSetEnabledArgs,
    ) -> SurfaceResult {
        crate::control::provider::set_enabled(self, caller, args).await
    }

    async fn provider_update(
        &self,
        caller: &Caller,
        args: crate::api::ProviderUpdateArgs,
    ) -> SurfaceResult {
        crate::control::provider::update(self, caller, args).await
    }

    async fn resolve_code_mode_exposed(&self, grant: &McpGrant) -> bool {
        if grant.client.is_some() {
            return false;
        }
        let gate_reason = self.inner.sandbox_probe.gate_reason();
        self.inner
            .code_mode_probes
            .resolve_exposed_with_sandbox(
                grant,
                crate::mcp::code_mode::DEFAULT_PROBE_WAIT,
                gate_reason.as_deref(),
            )
            .await
    }

    fn sandbox_gate_reason(&self) -> Option<String> {
        self.inner.sandbox_probe.gate_reason()
    }

    fn is_code_mode_disabled_live(&self, grant: &McpGrant) -> bool {
        if grant.code_mode_setting == goat2_contracts::ProviderCodeMode::Off {
            return true;
        }
        grant
            .provider_instance_id
            .as_deref()
            .and_then(|id| self.inner.providers.instance(id))
            .is_some_and(|inst| {
                crate::providers::settings::code_mode_of(&inst.config)
                    == goat2_contracts::ProviderCodeMode::Off
            })
    }

    fn provider_version(&self, grant: &McpGrant) -> Option<String> {
        grant
            .provider_instance_id
            .as_deref()
            .and_then(|id| self.inner.providers.probe_version(id))
    }

    fn record_mcp_initialize(
        &self,
        grant: &McpGrant,
        client_name: Option<&str>,
        has_native_code_mode: bool,
    ) {
        if grant.client.is_some() {
            return;
        }
        self.inner.code_mode_probes.record_mcp_initialize(
            &grant.thread_id,
            grant.process_generation,
            client_name,
            has_native_code_mode,
        );
    }

    fn screen_supervisor(&self) -> Option<std::sync::Arc<crate::screen::supervisor::Supervisor>> {
        Some(self.inner.screen.clone())
    }

    fn cell_journals(&self) -> Option<std::sync::Arc<crate::screen::journal::CellJournalStore>> {
        Some(self.inner.cell_journals.clone())
    }

    fn ephemeral_scripts(
        &self,
    ) -> Option<std::sync::Arc<crate::screen::journal::EphemeralScriptStore>> {
        Some(self.inner.ephemeral_scripts.clone())
    }

    fn turn_code_task_count(
        &self,
        caller: &Caller,
    ) -> std::sync::Arc<std::sync::atomic::AtomicU32> {
        self.inner
            .turn_code_task_counts
            .lock()
            .expect("turn_code_task_counts")
            .entry(caller.thread_id.clone())
            .or_insert_with(|| std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0)))
            .clone()
    }

    fn redact_text(&self, text: &str) -> String {
        let without_live = self.inner.approval_values.redact(text);
        let without_secrets = crate::secrets::redact::redact_text(&without_live);
        crate::auth::redact_client_tokens(&without_secrets)
    }

    async fn record_code_cell_item(
        &self,
        caller: &Caller,
        cell_id: &str,
        status: goat2_contracts::ScreenRunStatus,
        action: goat2_contracts::ScreenCellActionKind,
        started_at: String,
        duration_ms: u64,
    ) {
        let Ok(_guard) = self.fence(caller).await else {
            return;
        };
        let screen_turn_id = self
            .runtime_of(&caller.thread_id)
            .and_then(|rt| rt.screen_turn_id);
        let completed_at = crate::util::now_rfc3339();
        let item = goat2_contracts::TurnItem {
            id: ItemId::from(cell_id),
            thread_id: caller.thread_id.clone(),
            run_id: Some(caller.run_id.clone()),
            provider_thread_id: None,
            provider_turn_id: screen_turn_id,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 0,
            status: goat2_contracts::TurnItemStatus::Completed,
            title: None,
            started_at: Some(started_at),
            completed_at: Some(completed_at.clone()),
            updated_at: completed_at,
            body: goat2_contracts::TurnItemBody::ScreenCell {
                cell_status: status,
                action,
                engine: None,
                duration_ms,
                images: Vec::new(),
            },
        };
        let _ = self.append(
            &caller.thread_id,
            vec![LogEvent::ItemCompleted(Box::new(
                goat2_contracts::ItemCompleted {
                    run_id: caller.run_id.clone(),
                    item,
                    engine_locator: None,
                    blob: None,
                },
            ))],
        );
    }

    async fn update_code_run_progress(
        &self,
        caller: &Caller,
        cell_id: &str,
        title: Option<String>,
        inner_calls: Vec<goat2_contracts::CodeRunInnerCall>,
        total: u32,
    ) {
        let tool_summary =
            goat2_contracts::format_code_run_summary(&inner_calls, Some(total), title.as_deref());
        let snapshot = crate::mcp::cell_recover::CodeRunSnapshot {
            cell_id: cell_id.to_owned(),
            title,
            inner_calls,
            inner_calls_total: total,
            tool_summary,
        };
        self.inner.cell_recovery.set_active_code(
            &caller.thread_id,
            &caller.run_id,
            snapshot.clone(),
        );
        self.rebroadcast_code_run_progress(&caller.thread_id, &caller.run_id, &snapshot);
    }

    async fn finish_code_run_progress(
        &self,
        caller: &Caller,
        cell_id: &str,
        title: Option<String>,
        inner_calls: Vec<goat2_contracts::CodeRunInnerCall>,
        total: u32,
    ) {
        let tool_summary =
            goat2_contracts::format_code_run_summary(&inner_calls, Some(total), title.as_deref());
        let snapshot = crate::mcp::cell_recover::CodeRunSnapshot {
            cell_id: cell_id.to_owned(),
            title,
            inner_calls,
            inner_calls_total: total,
            tool_summary,
        };
        self.inner
            .cell_recovery
            .clear_active_code(&caller.thread_id, &caller.run_id);
        self.inner.cell_recovery.record_completed_code(
            &caller.thread_id,
            &caller.run_id,
            snapshot.clone(),
        );
        self.rebroadcast_code_run_progress(&caller.thread_id, &caller.run_id, &snapshot);
    }

    async fn provider_set_default(
        &self,
        caller: &Caller,
        args: crate::api::ProviderSetDefaultArgs,
    ) -> SurfaceResult {
        crate::control::provider::set_default(self, caller, args).await
    }

    async fn provider_diagnose(
        &self,
        _caller: &Caller,
        args: crate::api::ProviderDiagnoseArgs,
    ) -> SurfaceResult {
        crate::control::provider_diagnosis::diagnose(self, args).await
    }

    async fn provider_addable_list(
        &self,
        _caller: &Caller,
        args: crate::api::ProviderAddableListArgs,
    ) -> SurfaceResult {
        crate::control::provider_diagnosis::addable_list(self, args).await
    }

    async fn provider_check(
        &self,
        caller: &Caller,
        args: crate::api::ProviderCheckArgs,
    ) -> SurfaceResult {
        crate::control::provider::check(self, caller, args).await
    }

    async fn machine_status(
        &self,
        caller: &Caller,
        args: crate::api::MachineStatusArgs,
    ) -> SurfaceResult {
        crate::control::machine::status(self, caller, args).await
    }

    async fn machine_connect(
        &self,
        caller: &Caller,
        args: crate::api::MachineConnectArgs,
    ) -> SurfaceResult {
        crate::control::machine::connect(self, caller, args).await
    }

    async fn machine_trust(
        &self,
        caller: &Caller,
        args: crate::api::MachineTrustArgs,
    ) -> SurfaceResult {
        crate::control::machine::trust(self, caller, args).await
    }

    async fn machine_forget(
        &self,
        caller: &Caller,
        args: crate::api::MachineForgetArgs,
    ) -> SurfaceResult {
        crate::control::machine::forget(self, caller, args).await
    }

    async fn machine_cordon(
        &self,
        caller: &Caller,
        args: crate::api::MachineCordonArgs,
    ) -> SurfaceResult {
        crate::control::machine::cordon(self, caller, args).await
    }

    async fn machine_uncordon(
        &self,
        caller: &Caller,
        args: crate::api::MachineUncordonArgs,
    ) -> SurfaceResult {
        crate::control::machine::uncordon(self, caller, args).await
    }

    async fn machine_drain(
        &self,
        caller: &Caller,
        args: crate::api::MachineDrainArgs,
    ) -> SurfaceResult {
        crate::control::machine::drain(self, caller, args).await
    }

    async fn machine_complete_drain(
        &self,
        caller: &Caller,
        args: crate::api::MachineCompleteDrainArgs,
    ) -> SurfaceResult {
        crate::control::machine::complete_drain(self, caller, args).await
    }

    async fn machine_placement(
        &self,
        caller: &Caller,
        args: crate::api::MachinePlacementArgs,
    ) -> SurfaceResult {
        crate::control::machine::placement(self, caller, args).await
    }

    async fn decision_request(&self, caller: &Caller, args: DecisionRequestArgs) -> SurfaceResult {
        const VALID_PROFILES: &[&str] =
            &["observer", "worker", "manager", "merge-manager", "owner"];
        let title = args.title.trim();
        if title.is_empty() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "title must not be empty",
            );
        }
        let context_raw = args.context.trim();
        if context_raw.is_empty() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "context must not be empty",
            );
        }
        if args.options.is_empty() || args.options.len() > 20 {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "options must contain between 1 and 20 items",
            );
        }
        let mut seen_ids = std::collections::HashSet::with_capacity(args.options.len());
        for option in &args.options {
            let opt_id = option.id.trim();
            if opt_id.is_empty() {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "every decision option must have a non-empty id",
                );
            }
            if option.label.trim().is_empty() {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "every decision option must have a non-empty label",
                );
            }
            if !seen_ids.insert(opt_id.to_owned()) {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    format!("duplicate decision option id '{opt_id}'"),
                );
            }
        }
        if let Some(ref rec) = args.recommended
            && !seen_ids.contains(rec.trim())
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                format!("recommended option '{rec}' does not match any option id"),
            );
        }
        let required_profile = match args.required_profile.as_deref() {
            Some(raw) => {
                let trimmed = raw.trim();
                if !VALID_PROFILES.contains(&trimmed) {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        format!(
                            "unknown requiredProfile '{raw}'; expected one of: {}",
                            VALID_PROFILES.join(", ")
                        ),
                    );
                }
                Some(trimmed.to_owned())
            }
            None => None,
        };
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let expires_at = match args.expires_at.as_deref().map(crate::bot::asks::expiry) {
            Some(Err(message)) => {
                return err(ErrorCode::InvalidRequest, "invalid_params", message);
            }
            Some(Ok(at)) => Some(at),
            None => None,
        };
        let summary = clamp_chars(title, NEEDS_YOU_SUMMARY_MAX_CHARS);
        let full_context = match required_profile.as_deref() {
            Some(profile) => format!("{context_raw}\n\nRequired profile: {profile}"),
            None => context_raw.to_owned(),
        };
        let expected_context = Some(clamp_chars(&full_context, REQUEST_CONTEXT_MAX_CHARS));
        let build_ok = |request_id: &RequestId, state: &str| {
            let decision_id = format!("decision:{}:{request_id}", caller.thread_id);
            let item = if state == "open" {
                self.inner
                    .store
                    .card(&caller.thread_id)
                    .and_then(|c| crate::bot::decisions::items_of(self, &c, None).ok())
                    .and_then(|items| items.into_iter().find(|it| it.id == decision_id))
                    .map(|mut it| {
                        it.clamp_for_wire();
                        it
                    })
            } else {
                None
            };
            let mut payload = json!({
                "id": decision_id,
                "requestId": request_id,
                "status": state,
                "title": summary,
                "expiresAt": expires_at,
                "item": item,
            });
            if let Some(ref profile) = required_profile {
                payload["requiredProfile"] = json!(profile);
            }
            SurfaceResult::ok(payload)
        };
        let request_id = match &args.client_request_id {
            Some(key) => RequestId::new(format!(
                "dec_{}",
                crate::util::stable_id(&[caller.thread_id.as_str(), "decision.request", key])
            )),
            None => RequestId::new(new_id("req")),
        };
        let matches_existing = |existing: &RequestOpened| {
            existing.summary == summary
                && existing.context == expected_context
                && existing.options.as_ref() == Some(&args.options)
                && existing.recommended == args.recommended
                && existing.expires_at == expires_at
        };
        if args.client_request_id.is_some() {
            if let Some(existing) = self.inner.store.fold(&caller.thread_id).and_then(|f| {
                f.open_requests
                    .into_iter()
                    .find(|r| r.request_id == request_id)
            }) {
                if matches_existing(&existing) {
                    return build_ok(&request_id, "open");
                }
                return err(
                    ErrorCode::Conflict,
                    "idempotency_mismatch",
                    "clientRequestId was already used with different decision arguments",
                );
            }
            let existing = match self.whole_log(&caller.thread_id).await {
                Ok(lines) => lines.into_iter().find_map(|l| match l.event {
                    LogEvent::RequestOpened(r) if r.request_id == request_id => Some(r),
                    _ => None,
                }),
                Err(e) => return *e,
            };
            if let Some(existing) = existing {
                if matches_existing(&existing) {
                    return build_ok(&request_id, "resolved");
                }
                return err(
                    ErrorCode::Conflict,
                    "idempotency_mismatch",
                    "clientRequestId was already used with different decision arguments",
                );
            }
        }
        let opened = RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            computer_use_app: None,
            opened_at: None,
            request_id: request_id.clone(),
            run_id: None,
            item_id: None,
            kind: RequestKind::Decision,
            summary: summary.clone(),
            context: expected_context,
            options: Some(args.options),
            recommended: args.recommended,
            item: None,
            origin: Some(RequestOrigin::Agent),
            expires_at: expires_at.clone(),
            secret: None,
            handoff: None,
            code_cell_approval: None,
        };
        if let Err(e) = self.append(
            &caller.thread_id,
            vec![LogEvent::RequestOpened(opened.clone())],
        ) {
            return internal(e);
        }
        if caller.kind == ThreadKind::Worker {
            tokio::spawn(crate::bot::routing::opened(
                self.clone(),
                caller.thread_id.clone(),
                opened,
            ));
        }
        build_ok(&request_id, "open")
    }

    async fn task_read(&self, caller: &Caller, args: TaskReadArgs) -> SurfaceResult {
        let remote_host =
            match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
                Ok(h) => h,
                Err(e) => return e,
            };
        if remote_host.is_some() {
            let status_res = crate::mcp::remote_dispatch::thread_status(
                self,
                caller,
                crate::api::ThreadStatusArgs {
                    thread_id: args.task_id.clone(),
                    host: args.host,
                },
            )
            .await;
            return match status_res {
                SurfaceResult::Ok {
                    mut value,
                    meta,
                    images,
                } => {
                    if let Some(obj) = value.as_object_mut() {
                        obj.entry("taskId".to_owned())
                            .or_insert_with(|| json!(args.task_id));
                    }
                    SurfaceResult::Ok {
                        value,
                        meta,
                        images,
                    }
                }
                other => other,
            };
        }
        let card = match if args.task_id == caller.thread_id {
            self.readable_local_thread(&args.task_id)
        } else {
            self.own_child_or_launch(caller, &args.task_id)
        } {
            Ok(c) => c,
            Err(e) => return *e,
        };
        let store = self.inner.store.clone();
        let id = card.id.clone();
        let lines =
            match tokio::task::spawn_blocking(move || store.read_page(&id, u64::MAX, 20)).await {
                Ok(Ok((lines, _))) => cap_thread_read_lines(lines, THREAD_READ_PAGE_MAX_BYTES).0,
                Ok(Err(e)) => return internal(e),
                Err(e) => return internal(e),
            };
        let rt = self.runtime_of(&card.id);
        let busy = rt.as_ref().is_some_and(|r| r.busy);
        let report_json = rt.and_then(|r| r.report).map(|(outcome, summary)| {
            json!({
                "outcome": outcome,
                "summary": summary,
            })
        });
        let status = if busy {
            json!("running")
        } else {
            json!(card.status)
        };
        let fenced_card = self.with_fence(card);
        SurfaceResult::ok(json!({
            "taskId": fenced_card.id,
            "threadId": fenced_card.id,
            "status": status,
            "running": busy,
            "card": card_json(&fenced_card),
            "lines": lines,
            "result": report_json,
        }))
    }

    async fn task_cancel(&self, caller: &Caller, args: TaskCancelArgs) -> SurfaceResult {
        match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
            Ok(Some(peer_host)) => {
                return err(
                    ErrorCode::Unavailable,
                    "not_supported",
                    format!("Remote task.cancel on host '{peer_host}' is not available yet"),
                );
            }
            Ok(None) => {}
            Err(e) => return e,
        }
        let reason = match args.reason.as_deref() {
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "reason must not be blank",
                    );
                }
                if trimmed.encode_utf16().count() > 2000 {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "reason exceeds 2000 characters",
                    );
                }
                Some(trimmed.to_owned())
            }
            None => None,
        };
        if let Some(ref req_id) = args.client_request_id
            && (req_id.trim().is_empty() || req_id.encode_utf16().count() > 256)
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "clientRequestId must be 1 to 256 non-blank characters",
            );
        }
        let card = match self.own_child_or_launch(caller, &args.task_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        if let Err(result) = crate::mcp::extra_dispatch::authorize_task_cancel(self, caller).await {
            return result;
        }
        let reserved_key = if let Some(ref req_id) = args.client_request_id {
            let key = crate::mcp::keys::key_for(caller.thread_id.as_str(), "task.cancel", req_id);
            let key_args = json!({
                "taskId": args.task_id,
                "reason": reason,
            });
            let handle = self.keys();
            match &handle.0 {
                crate::mcp::keys::Keys::Durable(store) => {
                    let store_c = store.clone();
                    let k_c = key.clone();
                    let a_c = key_args.clone();
                    match tokio::task::spawn_blocking(move || {
                        store_c.reserve(&k_c, &a_c, crate::mcp::keys::now_ms())
                    })
                    .await
                    {
                        Ok(Ok(crate::mcp::keys::Found::Reserved)) => Some((store.clone(), key)),
                        Ok(Ok(crate::mcp::keys::Found::Replay(prev))) => return *prev,
                        Ok(Ok(crate::mcp::keys::Found::Mismatch)) => {
                            return err(
                                ErrorCode::Conflict,
                                "idempotency_mismatch",
                                "Key already used with different arguments",
                            );
                        }
                        Ok(Ok(crate::mcp::keys::Found::Unknown)) => {
                            return err(
                                ErrorCode::UnknownOutcome,
                                "outcome_unknown",
                                "The original call did not complete",
                            );
                        }
                        Ok(Err(_)) | Err(_) => {
                            return SurfaceResult::err(
                                ErrorCode::Unavailable,
                                "storage_failed",
                                "The call could not be recorded, so nothing ran",
                                true,
                            );
                        }
                    }
                }
                crate::mcp::keys::Keys::Unavailable => {
                    return SurfaceResult::err(
                        ErrorCode::Unavailable,
                        "storage_failed",
                        "The call could not be recorded, so nothing ran",
                        true,
                    );
                }
                crate::mcp::keys::Keys::Memory => None,
            }
        } else {
            None
        };
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => {
                if let Some((store, key)) = reserved_key {
                    let _ = tokio::task::spawn_blocking(move || store.release(&key)).await;
                }
                return *e;
            }
        };
        let result = match ask(self, &card.id, |tx| Msg::CancelTask {
            reason: reason.clone(),
            stopped_by: None,
            reply: tx,
        })
        .await
        {
            Ok(outcome) => SurfaceResult::ok(json!({
                "taskId": card.id,
                "threadId": card.id,
                "cancelled": outcome.cancelled,
                "status": outcome.status,
                "stoppedRunId": outcome.stopped_run_id,
                "reason": reason,
            })),
            Err(r) => {
                let e = crate::api::command_error(r.code, r.message);
                SurfaceResult::err(e.code, e.reason, e.message, e.retryable)
            }
        };
        if let Some((store, key)) = reserved_key {
            let res_clone = result.clone();
            let _ = tokio::task::spawn_blocking(move || {
                if res_clone.is_ok() {
                    store.complete(&key, &res_clone, crate::mcp::keys::now_ms())
                } else {
                    store.release(&key)
                }
            })
            .await;
        }
        result
    }

    async fn thread_search(&self, caller: &Caller, args: ThreadSearchArgs) -> SurfaceResult {
        if outside_client_for_caller(caller).is_none()
            && !crate::bot::capabilities::effective_thread_capabilities(self, &caller.thread_id)
                .history
        {
            return err(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This thread cannot search conversation history.",
            );
        }
        match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
            Ok(Some(peer_host)) => {
                return err(
                    ErrorCode::Unavailable,
                    "not_supported",
                    format!("Remote thread.search on host '{peer_host}' is not available yet"),
                );
            }
            Ok(None) => {}
            Err(e) => return e,
        }
        let query = args.query.trim();
        if query.is_empty() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "query must not be empty",
            );
        }
        if query.chars().count() > goat2_contracts::THREAD_SEARCH_QUERY_MAX_CHARS {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                format!(
                    "query exceeds {} characters",
                    goat2_contracts::THREAD_SEARCH_QUERY_MAX_CHARS
                ),
            );
        }
        if args.project_id.is_some() && args.all_projects == Some(true) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "Cannot pass both projectId and allProjects: true",
            );
        }
        let offset = match args.cursor.as_deref() {
            Some(raw) => match raw.trim().parse::<usize>() {
                Ok(n) => n,
                Err(_) => {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "Invalid cursor",
                    );
                }
            },
            None => 0,
        };
        let detail = args.detail.unwrap_or_default();
        let limit = args
            .limit
            .unwrap_or(20)
            .clamp(1, goat2_contracts::THREAD_SEARCH_LIMIT_MAX) as usize;
        let caller_card = self.inner.store.card(&caller.thread_id);
        let caller_project = caller_card.as_ref().and_then(|c| c.project_id.clone());
        let is_bot_caller = caller.kind == ThreadKind::Bot
            || caller_card
                .as_ref()
                .is_some_and(|c| c.kind == ThreadKind::Bot);
        let effective_project_id = if args.all_projects == Some(true) {
            None
        } else if args.project_id.is_some() {
            args.project_id.clone()
        } else if args.all_projects == Some(false) {
            caller_project
        } else if is_bot_caller {
            None
        } else {
            caller_project
        };
        let scope = if effective_project_id.is_some() {
            "project"
        } else {
            "all_projects"
        };

        let pack_search_page = |candidates: Vec<(serde_json::Value, serde_json::Value)>,
                                total: usize,
                                upstream_next_offset: Option<usize>,
                                upstream_truncated: bool| {
            let candidate_count = candidates.len();
            let build_payload = |packed: &[(serde_json::Value, serde_json::Value)]| {
                let returned = packed.len();
                let truncated_by_budget = returned < candidate_count;
                let next_offset = if truncated_by_budget {
                    Some(offset.saturating_add(returned))
                } else {
                    upstream_next_offset
                };
                let next_cursor = next_offset.map(|n| n.to_string());
                let has_more = next_cursor.is_some();
                let hits: Vec<serde_json::Value> = packed.iter().map(|(h, _)| h.clone()).collect();
                let threads: Vec<serde_json::Value> =
                    packed.iter().map(|(_, t)| t.clone()).collect();
                let mut value = json!({
                    "scope": scope,
                    "detail": detail.as_str(),
                    "hits": hits,
                    "threads": threads,
                    "returned": returned,
                    "total": total,
                    "hasMore": has_more,
                    "truncated": upstream_truncated || has_more,
                    "truncatedByBudget": truncated_by_budget,
                    "nextCursor": next_cursor,
                });
                if scope == "project" && total == 0 {
                    value["hint"] = json!(
                        "Showing matches in current project only (0 matches). Pass allProjects: true to search across all projects."
                    );
                }
                value
            };

            let mut packed: Vec<(serde_json::Value, serde_json::Value)> =
                Vec::with_capacity(candidate_count);
            let mut used_bytes = build_payload(&[]).to_string().len() + 48;
            for (hit, thread) in candidates {
                let hit_bytes = hit.to_string().len();
                let thread_bytes = thread.to_string().len();
                let comma = usize::from(!packed.is_empty()) * 2;
                let added = hit_bytes + thread_bytes + comma;
                if !packed.is_empty() && used_bytes + added > MCP_LIST_PAGE_MAX_BYTES {
                    break;
                }
                used_bytes += added;
                packed.push((hit, thread));
            }
            let mut payload = build_payload(&packed);
            while packed.len() > 1 && payload.to_string().len() > MCP_LIST_PAGE_MAX_BYTES {
                packed.pop();
                payload = build_payload(&packed);
            }
            SurfaceResult::ok(payload)
        };

        if let Some(search_result) = self
            .search_threads(crate::search::SearchRequest {
                query: query.to_owned(),
                project_ids: effective_project_id.clone().map(|p| vec![p]),
                limit,
                offset,
                ..Default::default()
            })
            .await
        {
            return match search_result {
                Ok(res) => {
                    let candidates: Vec<(serde_json::Value, serde_json::Value)> = res
                        .matches
                        .iter()
                        .map(|m| {
                            let snippet = match detail {
                                ListDetail::Summary => {
                                    compact_single_line(&m.snippet, SUMMARY_LINE_MAX_CHARS)
                                        .unwrap_or_default()
                                }
                                ListDetail::Full => m.snippet.clone(),
                            };
                            let mut hit = json!({
                                "threadId": m.thread_id,
                                "title": match detail {
                                    ListDetail::Summary => compact_single_line(&m.title, SUMMARY_LINE_MAX_CHARS).unwrap_or_default(),
                                    ListDetail::Full => m.title.clone(),
                                },
                                "status": m.status,
                                "updatedAt": m.updated_at,
                                "source": m.source,
                                "snippet": snippet,
                            });
                            if detail == ListDetail::Full || m.archived {
                                hit["archived"] = json!(m.archived);
                            }
                            if let Some(ref h) = m.host {
                                hit["host"] = json!(h);
                            }
                            if let Some(pid) = &m.project_id {
                                hit["projectId"] = json!(pid);
                            }
                            if let Some(mid) = &m.message_id {
                                hit["messageId"] = json!(mid);
                            }
                            if detail == ListDetail::Full
                                && let Some(at) = &m.message_created_at
                            {
                                hit["messageCreatedAt"] = json!(at);
                            }
                            if let Some(rid) = &m.run_id {
                                hit["runId"] = json!(rid);
                            }
                            let thread = if let Some(ref h) = m.host {
                                let mut entry = json!({
                                    "threadId": m.thread_id,
                                    "host": h,
                                    "title": match detail {
                                        ListDetail::Summary => compact_single_line(&m.title, SUMMARY_LINE_MAX_CHARS).unwrap_or_default(),
                                        ListDetail::Full => m.title.clone(),
                                    },
                                    "status": m.status,
                                    "updatedAt": m.updated_at,
                                });
                                if let Some(pid) = &m.project_id {
                                    entry["projectId"] = json!(pid);
                                }
                                entry
                            } else {
                                match self.inner.store.card(&m.thread_id) {
                                    Some(card) => {
                                        let busy = self
                                            .runtime_of(&card.id)
                                            .is_some_and(|rt| rt.busy);
                                        let fenced = self.with_fence(card);
                                        match detail {
                                            ListDetail::Summary => {
                                                thread_summary_json(&fenced, busy)
                                            }
                                            ListDetail::Full => thread_full_json(&fenced, busy),
                                        }
                                    }
                                    None => json!({
                                        "threadId": m.thread_id,
                                        "title": m.title,
                                        "status": m.status,
                                        "updatedAt": m.updated_at,
                                    }),
                                }
                            };
                            (hit, thread)
                        })
                        .collect();
                    pack_search_page(candidates, res.total, res.next_offset, res.truncated)
                }
                Err(e) => internal(e),
            };
        }
        let needle = query.to_lowercase();
        let mut matches: Vec<_> = self
            .inner
            .store
            .cards()
            .into_iter()
            .filter(|c| {
                effective_project_id
                    .as_ref()
                    .is_none_or(|pid| c.project_id.as_ref() == Some(pid))
            })
            .filter(|c| c.title.to_lowercase().contains(&needle))
            .collect();
        matches.sort_by(|a, b| {
            thread_card_order(&a.updated_at, a.id.as_str(), &b.updated_at, b.id.as_str())
        });
        let total = matches.len();
        let page: Vec<_> = matches.into_iter().skip(offset).take(limit).collect();
        let next_offset = offset.saturating_add(page.len());
        let upstream_next_offset = (next_offset < total).then_some(next_offset);
        let candidates: Vec<(serde_json::Value, serde_json::Value)> = page
            .into_iter()
            .map(|c| {
                let busy = self.runtime_of(&c.id).is_some_and(|rt| rt.busy);
                let snippet = match detail {
                    ListDetail::Summary => {
                        compact_single_line(&c.title, SUMMARY_LINE_MAX_CHARS).unwrap_or_default()
                    }
                    ListDetail::Full => c.title.clone(),
                };
                let mut hit = json!({
                    "threadId": c.id,
                    "title": snippet,
                    "status": c.status,
                    "updatedAt": c.updated_at,
                    "source": "title",
                    "snippet": snippet,
                });
                if detail == ListDetail::Full || c.archived_at.is_some() {
                    hit["archived"] = json!(c.archived_at.is_some());
                }
                if let Some(pid) = &c.project_id {
                    hit["projectId"] = json!(pid);
                }
                let fenced = self.with_fence(c);
                let thread = match detail {
                    ListDetail::Summary => thread_summary_json(&fenced, busy),
                    ListDetail::Full => thread_full_json(&fenced, busy),
                };
                (hit, thread)
            })
            .collect();
        pack_search_page(candidates, total, upstream_next_offset, false)
    }

    async fn thread_unwatch(&self, caller: &Caller, args: ThreadUnwatchArgs) -> SurfaceResult {
        // Honest refusal: completion watch bindings live in `remote_dispatch.rs` (owned by another
        // lane), so claiming `unwatched: true` without cancelling the watcher would mislead callers.
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "thread.unwatch is not supported yet because completion watch cancellation is not wired in remote_dispatch.",
            false,
        )
    }

    async fn dispatch_extra(
        &self,
        caller: &Caller,
        path: &str,
        args: serde_json::Value,
    ) -> Option<SurfaceResult> {
        if crate::mcp::artifacts::handles(path) {
            return crate::mcp::artifacts::handle_host(self, caller, path, args).await;
        }
        if crate::mcp::device_dispatch::handles(path) {
            return crate::mcp::device_dispatch::handle_host(self, caller, path, args).await;
        }
        if crate::mcp::control_extended::handles(path) {
            return crate::mcp::control_extended::handle_host(self, caller, path, args).await;
        }
        crate::mcp::extra_dispatch::handle_host(self, caller, path, args).await
    }

    async fn authorize_device_open(&self, caller: &Caller) -> Result<(), SurfaceResult> {
        crate::mcp::device_dispatch::authorize_device_access(self, caller).await
    }

    async fn authorize_part5(
        &self,
        caller: &Caller,
        path: &str,
        args: &serde_json::Value,
    ) -> Result<(), SurfaceError> {
        crate::mcp::part5_ops::authorize_host(self, caller, path, args).await
    }

    async fn dispatch_part5(
        &self,
        caller: &Caller,
        path: &str,
        args: serde_json::Value,
    ) -> Option<SurfaceResult> {
        crate::mcp::part5_ops::handle_host(self, caller, path, args).await
    }

    async fn appearance_theme_read(
        &self,
        _caller: &Caller,
        _args: crate::api::AppearanceThemeReadArgs,
    ) -> SurfaceResult {
        crate::appearance::mcp::theme_read(self).await
    }

    async fn appearance_theme_set(
        &self,
        caller: &Caller,
        args: goat2_contracts::AppearanceThemeSetInput,
    ) -> SurfaceResult {
        crate::appearance::mcp::theme_set(self, caller, args).await
    }

    async fn machine_color_set(
        &self,
        caller: &Caller,
        args: goat2_contracts::MachineColorSetInput,
    ) -> SurfaceResult {
        crate::appearance::mcp::machine_color_set(self, caller, args).await
    }
}

fn card_matches_statuses(card: &ThreadCard, busy: bool, wanted: &[String]) -> bool {
    let card_status = serde_json::to_value(&card.status)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    let outcome = card.latest_run_outcome.as_ref().and_then(|o| {
        serde_json::to_value(o)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
    });
    wanted.iter().any(|filter| match filter.as_str() {
        "running" | "busy" => busy || card_status == "running",
        "idle" => !busy && card_status == "idle",
        "needs_you" | "needsyou" => card.needs_you.is_some() || card_status == "needs_you",
        "completed" => !busy && outcome.as_deref() == Some("completed"),
        "failed" => card_status == "failed" || (!busy && outcome.as_deref() == Some("failed")),
        "cancelled" | "interrupted" => {
            !busy
                && matches!(
                    outcome.as_deref(),
                    Some("interrupted" | "stopped_by_person")
                )
        }
        other => card_status == other || outcome.as_deref() == Some(other),
    })
}

/// Pages prepared at once across the host (html.render; lane E review of 8c583c014a).
pub(crate) fn render_permits() -> &'static std::sync::Arc<tokio::sync::Semaphore> {
    static PERMITS: std::sync::OnceLock<std::sync::Arc<tokio::sync::Semaphore>> =
        std::sync::OnceLock::new();
    PERMITS.get_or_init(|| {
        std::sync::Arc::new(tokio::sync::Semaphore::new(
            crate::html_render::RENDERS_AT_ONCE,
        ))
    })
}

/// Every live thread folder that resolves on disk (as `resolve_existing_thread_cwd`: a missing,
/// unreadable or preparing worktree is no root), checked a few at a time with bounded probes
/// (fs_gate). A folder that does not answer is left out (narrower confinement, never wider), and so
/// is every folder not checked within twice the probe bound.
async fn resolved_thread_roots(cards: Vec<goat2_contracts::ThreadCard>) -> Vec<std::path::PathBuf> {
    const AT_ONCE: usize = 8;
    let mut roots = Vec::new();
    let mut pending = cards.into_iter();
    let mut running = tokio::task::JoinSet::new();
    let deadline = tokio::time::Instant::now() + 2 * goat2_host_worktree::fs_gate::PROBE_TIMEOUT;
    loop {
        while running.len() < AT_ONCE
            && let Some(card) = pending.next()
        {
            running.spawn(async move {
                crate::worktree::wiring::resolve_thread_cwd(&card)
                    .await
                    .ok()
                    .filter(|path| !path.trim().is_empty())
            });
        }
        match tokio::time::timeout_at(deadline, running.join_next()).await {
            Ok(Some(Ok(Some(root)))) => roots.push(std::path::PathBuf::from(root)),
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => break,
        }
    }
    roots
}

/// The MCP workspace roots with the ones holding `root` first and those whose folder is known not
/// to answer left out, so the confinement check in the blocking task neither waits on a stuck
/// unrelated folder nor reaches one before the match.
fn order_known_roots(
    root: String,
    known: Vec<std::path::PathBuf>,
) -> (String, Vec<std::path::PathBuf>) {
    let mut known: Vec<std::path::PathBuf> = known
        .into_iter()
        .filter(|path| !goat2_host_worktree::fs_gate::is_not_responding(path))
        .collect();
    known.sort_by_key(|path| !std::path::Path::new(&root).starts_with(path));
    (root, known)
}

/// The MCP workspace root's folder answers a bounded disk check (fs_gate) before the workspace
/// tool's blocking task touches it: a folder that never answers refuses the call within the
/// probe bound instead of holding a blocking thread and the call forever.
async fn workspace_root_answers(root: &str) -> Result<(), SurfaceResult> {
    let probe = std::path::PathBuf::from(root);
    goat2_host_worktree::fs_gate::probe(root, move || probe.is_dir())
        .await
        .map(|_| ())
        .map_err(|failure| {
            err(
                ErrorCode::Unavailable,
                "workspace_not_responding",
                failure.to_string(),
            )
        })
}

#[cfg(test)]
mod handoff_tests {
    use std::sync::Arc;

    use goat2_contracts::{
        HandoffLocation, HandoffTarget, HandoffTargetId, HandoffTargetKnown, HandoffTitle,
        LogEvent, ModelSelection, RequestHandoff, RequestId, RequestKind, RequestOpened,
        RequestOutcome, RequestSecretDelivery, RequestSecretInput, RunId, RuntimeMode,
        SecretRequestKindKnown, ThreadId, ThreadKind,
    };

    use crate::api::{Caller, ErrorCode, HandoffWithdrawArgs, McpHost, SurfaceResult};
    use crate::core::commands::{NewThread, create_thread};
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::{LaneAStore, ThreadStore};

    fn test_host() -> (tempfile::TempDir, Host, ThreadId, Caller) {
        test_host_with_app(None)
    }
    fn test_host_with_app(
        app_engine: Option<Arc<dyn crate::screen::app_port::AppEngine>>,
    ) -> (tempfile::TempDir, Host, ThreadId, Caller) {
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
        let mut opts = HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "ui-token".into(),
            dir.path().display().to_string(),
        );
        opts.app_engine = app_engine;
        let fake = Arc::new(FakeEngine::new(FakeScript::default()));
        let stall = StallRecorder::open(dir.path()).unwrap();
        let host = Host::open(opts, store, fake, stall).unwrap();
        let card = create_thread(
            &host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::User,
                side_chat_of: None,
                title: "Secret handoff test".into(),
                bot_id: None,
                parent: None,
                launched_by: None,
                engine: goat2_contracts::EngineConfig {
                    interaction_mode: None,
                    provider_instance_id: "codex".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "gpt-5.3-codex".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::ApprovalRequired,
                    cwd: dir.path().display().to_string(),
                },
                bot_work_kind: None,
            },
        )
        .unwrap();
        let run_id = RunId::new("run_handoff_1");
        host.runtime_update(&card.id, |rt| {
            rt.kind = Some(ThreadKind::User);
            rt.active_run = Some(run_id.clone());
            rt.session_alive = true;
            rt.process_generation = 1;
        });
        let caller = Caller {
            process_generation: 1,
            thread_id: card.id.clone(),
            run_id,
            kind: ThreadKind::User,
        };
        (dir, host, card.id, caller)
    }

    async fn screen_value(host: &Host, caller: &Caller, code: &str) -> serde_json::Value {
        let result = host
            .screen_run(
                caller,
                serde_json::from_value(serde_json::json!({"code":code})).unwrap(),
                true,
            )
            .await;
        let SurfaceResult::Ok { value, .. } = result else {
            panic!("screen call failed: {result:?}")
        };
        assert_eq!(value["status"], "completed", "{value}");
        value["value"].clone()
    }

    #[test]
    fn only_a_completed_cell_carries_the_images_it_returned() {
        use crate::screen::app_port::AppImage;
        use goat2_contracts::ScreenRunStatus;
        let image = |r: &str| AppImage {
            image_ref: r.into(),
            mime_type: "image/png",
            bytes: vec![1, 2, 3],
        };
        let held = || vec![image("a"), image("b")];
        let returned = serde_json::json!({"shot": {"imageRef": "a"}, "list": ["x"]});
        assert_eq!(
            super::attached_images(ScreenRunStatus::Completed, Some(&returned), held()),
            vec![image("a")]
        );
        for status in [
            ScreenRunStatus::Failed,
            ScreenRunStatus::Stopped,
            ScreenRunStatus::Deadline,
            ScreenRunStatus::ResourceExhausted,
        ] {
            assert!(
                super::attached_images(status.clone(), Some(&returned), held()).is_empty(),
                "{status:?} carries no images"
            );
        }
        assert!(super::attached_images(ScreenRunStatus::Completed, None, held()).is_empty());
    }

    /// Screenshots reach the live result only when the cell returns their imageRef, and never
    /// appear in the serialized (logged or JSON) form of the result.
    #[tokio::test]
    async fn screen_images_attach_only_when_the_cell_returns_their_ref() {
        use crate::screen::app_port::{AppImage, AppMethod, Effect, fake::FakeApp};
        crate::screen::test_support::ensure_helper();
        let app = Arc::new(FakeApp::new());
        let image = |r: &str| AppImage {
            image_ref: r.into(),
            mime_type: "image/png",
            bytes: vec![0x89, b'P', b'N', b'G', 7, 7, 7],
        };
        app.reply_with_image(
            AppMethod::ListApps,
            serde_json::json!({"imageRef": "shot-1", "width": 2}),
            image("shot-1"),
            Effect::NotSent,
        );
        app.reply_with_image(
            AppMethod::ListApps,
            serde_json::json!({"imageRef": "shot-2", "width": 2}),
            image("shot-2"),
            Effect::NotSent,
        );
        let (_dir, host, _, caller) = test_host_with_app(Some(app.clone()));
        let run = |code: &'static str| {
            let host = host.clone();
            let caller = caller.clone();
            async move {
                host.screen_run(
                    &caller,
                    serde_json::from_value(serde_json::json!({ "code": code })).unwrap(),
                    true,
                )
                .await
            }
        };
        let returned = run("const r = await screen.list_apps(); return r").await;
        let SurfaceResult::Ok { value, images, .. } = &returned else {
            panic!("{returned:?}")
        };
        assert_eq!(value["status"], "completed", "{value}");
        assert_eq!(value["value"]["imageRef"], "shot-1");
        assert_eq!(images.len(), 1);
        assert_eq!(images[0], image("shot-1"));
        let serialized = serde_json::to_string(&returned).unwrap();
        assert!(!serialized.contains("images"), "{serialized}");
        assert!(!serialized.contains("PNG"), "image bytes never serialize");

        let dropped = run("await screen.list_apps(); return 'not returned'").await;
        let SurfaceResult::Ok { value, images, .. } = &dropped else {
            panic!("{dropped:?}")
        };
        assert_eq!(value["status"], "completed", "{value}");
        assert!(
            images.is_empty(),
            "an image the cell did not return is dropped"
        );
    }

    fn png(width: u32, height: u32, tag: u8) -> Vec<u8> {
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&[8, 6, 0, 0, 0, tag]);
        bytes
    }

    #[test]
    fn image_size_reads_png_and_jpeg_headers_only() {
        let size = |mime: &str, bytes: &[u8]| {
            super::image_size(mime, bytes).map(|(w, h)| (w.get(), h.get()))
        };
        assert_eq!(size("image/png", &png(640, 480, 0)), Some((640, 480)));
        assert_eq!(size("image/png", &png(0, 480, 0)), None, "zero width");
        assert_eq!(
            size("image/png", &png(640, 480, 0)[..20]),
            None,
            "truncated"
        );
        assert_eq!(size("image/jpeg", &png(640, 480, 0)), None, "type mismatch");
        // SOI, an APP0 segment, then SOF0 with height 300 and width 400.
        let jpeg = [
            0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0, 0, 0xFF, 0xC0, 0, 11, 8, 0x01, 0x2C, 0x01, 0x90, 3,
        ];
        assert_eq!(size("image/jpeg", &jpeg), Some((400, 300)));
        assert_eq!(size("image/jpeg", &jpeg[..10]), None, "truncated");
        assert_eq!(size("image/gif", &jpeg), None);
    }

    /// Thumbnails (decision 2026-11-30): a completed cell's row keeps refs to at most four of the
    /// redacted screenshots it returned, stored in the thread's asset store; the log holds no
    /// bytes, and a failed cell keeps none.
    #[tokio::test]
    async fn a_completed_cell_row_keeps_up_to_four_returned_thumbnails() {
        use crate::screen::app_port::{AppImage, AppMethod, Effect, fake::FakeApp};
        crate::screen::test_support::ensure_helper();
        let app = Arc::new(FakeApp::new());
        for n in 0..6u8 {
            app.reply_with_image(
                AppMethod::ListApps,
                serde_json::json!({"imageRef": format!("shot-{n}")}),
                AppImage {
                    image_ref: format!("shot-{n}"),
                    mime_type: "image/png",
                    bytes: png(32, 24, n),
                },
                Effect::NotSent,
            );
        }
        let (_dir, host, thread, caller) = test_host_with_app(Some(app.clone()));
        let returned = host
            .screen_run(
                &caller,
                serde_json::from_value(serde_json::json!({"code":
                    "const out = []; for (let i = 0; i < 5; i++) out.push(await screen.list_apps()); return out"}))
                .unwrap(),
                true,
            )
            .await;
        let SurfaceResult::Ok { value, images, .. } = &returned else {
            panic!("{returned:?}")
        };
        assert_eq!(value["status"], "completed", "{value}");
        assert_eq!(
            images.len(),
            5,
            "the live result carries every returned image"
        );
        let failed = host
            .screen_run(
                &caller,
                serde_json::from_value(serde_json::json!({"code":
                    "const r = await screen.list_apps(); throw new Error(r.imageRef)"}))
                .unwrap(),
                true,
            )
            .await;
        assert!(matches!(failed, SurfaceResult::Ok { .. }), "{failed:?}");
        let rows: Vec<_> = host
            .inner
            .store
            .read_after(&thread, 0)
            .unwrap()
            .into_iter()
            .filter_map(|line| match line.event {
                LogEvent::ItemCompleted(done) => match done.item.body {
                    goat2_contracts::TurnItemBody::ScreenCell { images, .. } => Some(images),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        assert_eq!(rows.len(), 2, "one row per cell");
        let kept = &rows[0];
        assert_eq!(kept.len(), 4, "at most four thumbnails");
        for (n, image) in kept.iter().enumerate() {
            assert_eq!(
                (image.width.get(), image.height.get(), image.byte_len),
                (32, 24, png(32, 24, n as u8).len() as u64)
            );
            let (bytes, mime) = host
                .inner
                .assets
                .read_thread_blob(&thread, &image.attachment_id)
                .unwrap();
            assert_eq!((bytes, mime.as_str()), (png(32, 24, n as u8), "image/png"));
        }
        assert!(rows[1].is_empty(), "a failed cell keeps no thumbnails");
    }

    /// G36: an app call refused while computer-use permission waits for the person answers
    /// needs_human with the engine's request id; after a possible effect the failed result stays
    /// and names the request; a decline stays an ordinary error.
    #[tokio::test]
    async fn a_pending_computer_use_permission_answers_needs_human() {
        use crate::screen::app_port::{AppMethod, Effect, fake::FakeApp};
        crate::screen::test_support::ensure_helper();
        let app = Arc::new(FakeApp::new());
        app.fail(
            AppMethod::ListApps,
            "computer_use_permission_pending",
            Effect::NotSent,
        );
        app.fail(
            AppMethod::ListApps,
            "computer_use_permission_pending",
            Effect::NotSent,
        );
        app.reply(
            AppMethod::BindApp,
            serde_json::json!({"pid":42,"windowId":7}),
            Effect::NotSent,
        );
        app.reply(
            AppMethod::Click,
            serde_json::json!({"clicked":true}),
            Effect::Started,
        );
        app.fail(
            AppMethod::ListApps,
            "computer_use_permission_pending",
            Effect::NotSent,
        );
        app.fail(
            AppMethod::ListApps,
            "computer_use_permission_declined",
            Effect::NotSent,
        );
        let (_dir, host, thread, caller) = test_host_with_app(Some(app.clone()));
        let run = |code: &'static str| {
            let host = host.clone();
            let caller = caller.clone();
            async move {
                host.screen_run(
                    &caller,
                    serde_json::from_value(serde_json::json!({ "code": code })).unwrap(),
                    true,
                )
                .await
            }
        };
        let request = crate::cua::desk::permission_request_id(&thread, &caller.run_id);
        let pending = run("return await screen.list_apps()").await;
        let SurfaceResult::NeedsHuman { handoff, next, .. } = &pending else {
            panic!("{pending:?}")
        };
        assert_eq!(handoff.handoff_id, request.to_string());
        assert_eq!(
            (handoff.kind.as_str(), handoff.state.as_str()),
            ("approval", "pending")
        );
        assert!(handoff.title.contains("end your turn"), "{}", handoff.title);
        assert_eq!(
            next.as_ref().map(|n| (n.after.as_str(), n.path.as_str())),
            Some(("approval", "screen.run"))
        );

        // A cell that catches the refusal and finishes keeps its value, naming the request.
        let caught = run(
            "try { await screen.list_apps(); return 'no' } catch (e) { return 'caught ' + e.code }",
        )
        .await;
        let SurfaceResult::Ok { value, .. } = &caught else {
            panic!("{caught:?}")
        };
        assert_eq!(
            value["value"], "caught computer_use_permission_pending",
            "{value}"
        );
        assert_eq!(value["permissionRequestId"], request.to_string(), "{value}");

        let after_click = run("const a = await screen.app({window_id:7}); await a.click({window:[3,4]}); return await screen.list_apps()").await;
        let SurfaceResult::Ok { value, .. } = &after_click else {
            panic!("{after_click:?}")
        };
        assert_eq!(value["status"], "failed", "{value}");
        assert_eq!(
            value["possiblyLandedCallIds"].as_array().map(Vec::len),
            Some(1),
            "{value}"
        );
        assert_eq!(value["permissionRequestId"], request.to_string(), "{value}");

        let declined = run("return await screen.list_apps()").await;
        let SurfaceResult::Ok { value, .. } = &declined else {
            panic!("{declined:?}")
        };
        assert_eq!(value["status"], "failed", "{value}");
        assert!(value.get("permissionRequestId").is_none(), "{value}");
    }

    /// G36 review P2: after a grant, a revoke and a re-ask in the same run the engine has
    /// <base>_1 open, and needs_human names that attempt, not the closed base request.
    #[tokio::test]
    async fn needs_human_names_the_permission_attempt_that_is_open() {
        use crate::screen::app_port::{AppMethod, Effect, fake::FakeApp};
        use goat2_contracts::{RequestKind, RequestOpened, RequestOrigin, RequestResolved};
        crate::screen::test_support::ensure_helper();
        let app = Arc::new(FakeApp::new());
        app.fail(
            AppMethod::ListApps,
            "computer_use_permission_pending",
            Effect::NotSent,
        );
        let (_dir, host, thread, caller) = test_host_with_app(Some(app.clone()));
        let base = crate::cua::desk::permission_request_id(&thread, &caller.run_id);
        let attempt = RequestId::new(format!("{base}_1"));
        let opened = |id: &RequestId| {
            LogEvent::RequestOpened(RequestOpened {
                response_mode: None,
                restart_questions: None,
                resumed_after_restart: None,
                computer_use_app: None,
                opened_at: None,
                request_id: id.clone(),
                run_id: Some(caller.run_id.clone()),
                item_id: None,
                kind: RequestKind::Approval,
                summary: "Allow computer use".into(),
                context: None,
                options: None,
                recommended: None,
                item: None,
                origin: Some(RequestOrigin::Engine),
                expires_at: None,
                secret: None,
                handoff: None,
                code_cell_approval: None,
            })
        };
        host.append(
            &thread,
            vec![
                opened(&base),
                LogEvent::RequestResolved(RequestResolved {
                    request_id: base.clone(),
                    outcome: goat2_contracts::RequestOutcome::Withdrawn,
                    option_id: None,
                    text: None,
                    answers: None,
                }),
                opened(&attempt),
            ],
        )
        .unwrap();
        let pending = host
            .screen_run(
                &caller,
                serde_json::from_value(
                    serde_json::json!({"code":"return await screen.list_apps()"}),
                )
                .unwrap(),
                true,
            )
            .await;
        let SurfaceResult::NeedsHuman { handoff, .. } = &pending else {
            panic!("{pending:?}")
        };
        assert_eq!(handoff.handoff_id, attempt.to_string());
    }

    #[tokio::test]
    async fn screen_host_binds_and_clicks_app() {
        use crate::screen::app_port::{AppBinding, AppMethod, Effect, fake::FakeApp};
        crate::screen::test_support::ensure_helper();
        let app = Arc::new(FakeApp::new());
        app.reply(
            AppMethod::BindApp,
            serde_json::json!({"pid":42,"windowId":7}),
            Effect::NotSent,
        );
        app.reply(
            AppMethod::Click,
            serde_json::json!({"clicked":true}),
            Effect::Started,
        );
        let (_dir, host, _, caller) = test_host_with_app(Some(app.clone()));
        let value = screen_value(&host, &caller, "screen.debug=true; const a=await screen.app({window_id:7}); const r=await a.click({window:[3,4]}); return ({windowId:a.windowId, result:r.result.debug.value})").await;
        assert_eq!(
            value,
            serde_json::json!({"windowId":7,"result":{"clicked":true}})
        );
        let calls = app.calls();
        assert_eq!(
            calls.iter().map(|c| c.method).collect::<Vec<_>>(),
            vec![AppMethod::BindApp, AppMethod::Click]
        );
        assert_eq!(
            calls[1].ctx.binding,
            Some(AppBinding {
                pid: 42,
                window_id: 7
            })
        );
        assert_eq!(
            calls[1].args,
            serde_json::json!({"x":3,"y":4,"coordinate_space":"window_points"})
        );
    }

    #[tokio::test]
    async fn screen_host_refuses_call_past_cell_limit_without_sending() {
        use crate::screen::app_port::fake::FakeApp;
        crate::screen::test_support::ensure_helper();
        let app = Arc::new(FakeApp::new());
        let (_dir, host, _, caller) = test_host_with_app(Some(app.clone()));
        let value = screen_value(&host,&caller,"for (let i=0;i<64;i++) await screen.list_apps(); try { await screen.list_apps(); return 'sent' } catch(e) { return ({code:e.code,nothingSent:e.nothingSent,message:e.message}) }").await;
        assert_eq!(value["nothingSent"], true, "{value}");
        assert_eq!(value["code"], "call_limit", "{value}");
        assert_eq!(app.calls().len(), 64);
    }

    #[tokio::test]
    async fn screen_host_mixed_app_tab_calls_keep_order() {
        use crate::screen::app_port::{AppMethod, fake::FakeApp};
        crate::screen::test_support::ensure_helper();
        let app = Arc::new(FakeApp::new());
        let (_dir, host, _, caller) = test_host_with_app(Some(app.clone()));
        let value = screen_value(&host,&caller,"await screen.list_apps(); let error; try { await screen.listTabs() } catch(e) { error={code:e.code,nothingSent:e.nothingSent} } await screen.list_windows(); return error").await;
        assert_eq!(
            value,
            serde_json::json!({"code":"browser_unavailable","nothingSent":true})
        );
        assert_eq!(
            app.calls().iter().map(|c| c.method).collect::<Vec<_>>(),
            vec![AppMethod::ListApps, AppMethod::ListWindows]
        );
    }

    #[tokio::test]
    async fn screen_host_refuses_forged_previous_turn_and_other_thread_references() {
        use crate::screen::app_port::{AppMethod, Effect, fake::FakeApp};
        crate::screen::test_support::ensure_helper();
        let app = Arc::new(FakeApp::new());
        app.reply(
            AppMethod::BindApp,
            serde_json::json!({"pid":42,"windowId":7}),
            Effect::NotSent,
        );
        let (dir, host, thread, caller) = test_host_with_app(Some(app.clone()));
        let bound = screen_value(
            &host,
            &caller,
            "return await screen.bind_app({window_id:7})",
        )
        .await;
        let reference = bound["targetRef"].clone();
        assert!(reference["id"].is_string(), "{bound}");
        let try_ref = |reference: &serde_json::Value| {
            format!(
                "try {{ await screen.click({{targetRef:{reference}, x:3,y:4}}); return 'sent' }} catch(e) {{ return ({{code:e.code,nothingSent:e.nothingSent}}) }}"
            )
        };
        let before = app.calls().len();
        let forged = screen_value(
            &host,
            &caller,
            &try_ref(&serde_json::json!({"id":"forged","kind":"app"})),
        )
        .await;
        assert_eq!(
            forged,
            serde_json::json!({"code":"stale_reference","nothingSent":true})
        );
        assert_eq!(app.calls().len(), before);
        host.runtime_update(&thread, |rt| rt.screen_turn_id = Some("next-turn".into()));
        let stale = screen_value(&host, &caller, &try_ref(&reference)).await;
        assert_eq!(
            stale,
            serde_json::json!({"code":"stale_reference","nothingSent":true})
        );
        assert_eq!(app.calls().len(), before);
        let card = create_thread(
            &host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::User,
                side_chat_of: None,
                title: "Another thread".into(),
                bot_id: None,
                parent: None,
                launched_by: None,
                engine: goat2_contracts::EngineConfig {
                    interaction_mode: None,
                    provider_instance_id: "codex".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "gpt-5.3-codex".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::ApprovalRequired,
                    cwd: dir.path().display().to_string(),
                },
                bot_work_kind: None,
            },
        )
        .unwrap();
        let other_run = RunId::new("other_run");
        host.runtime_update(&card.id, |rt| {
            rt.kind = Some(ThreadKind::User);
            rt.active_run = Some(other_run.clone());
            rt.session_alive = true;
            rt.process_generation = 1;
        });
        let other = Caller {
            thread_id: card.id,
            run_id: other_run,
            process_generation: 1,
            kind: ThreadKind::User,
        };
        let cross_thread = screen_value(&host, &other, &try_ref(&reference)).await;
        assert_eq!(
            cross_thread,
            serde_json::json!({"code":"stale_reference","nothingSent":true})
        );
        assert_eq!(app.calls().len(), before);
    }

    #[tokio::test]
    async fn dropped_screen_request_keeps_started_call_row_before_run_end() {
        use crate::screen::app_port::{
            AppCallCtx, AppEngine, AppError, AppMethod, AppReadiness, AppReply,
        };
        struct BlockingApp {
            started: tokio::sync::Notify,
            release: tokio::sync::Notify,
        }
        #[async_trait::async_trait]
        impl AppEngine for BlockingApp {
            async fn readiness(&self, _: &ThreadId) -> AppReadiness {
                AppReadiness::Ready
            }
            async fn call(
                &self,
                _: AppCallCtx,
                _: AppMethod,
                _: serde_json::Value,
            ) -> Result<AppReply, AppError> {
                self.started.notify_one();
                self.release.notified().await;
                Ok(AppReply {
                    value: serde_json::json!({}),
                    effect: crate::screen::app_port::Effect::Started,
                    image: None,
                })
            }
        }
        crate::screen::test_support::ensure_helper();
        let app = Arc::new(BlockingApp {
            started: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        });
        let (dir, host, thread, caller) = test_host_with_app(Some(app.clone()));
        host.append(
            &thread,
            vec![LogEvent::RunStarted(goat2_contracts::RunStarted {
                run_id: caller.run_id.clone(),
                input_ids: vec![],
                generation: 1,
                engine_ref: None,
            })],
        )
        .unwrap();
        let worker = host.clone();
        let invoking = caller.clone();
        let task = tokio::spawn(async move {
            worker
                .screen_run(
                    &invoking,
                    serde_json::from_value(
                        serde_json::json!({"code":"return await screen.launch({name:'Example'})"}),
                    )
                    .unwrap(),
                    true,
                )
                .await
        });
        tokio::time::timeout(std::time::Duration::from_secs(10), app.started.notified())
            .await
            .unwrap();
        task.abort();
        let _ = task.await;
        host.inner.screen.cancel(thread.as_str());
        app.release.notify_one();
        let guard = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            host.fence_lock(&thread).lock_owned(),
        )
        .await
        .unwrap();
        host.runtime_update(&thread, |rt| rt.active_run = None);
        host.append(
            &thread,
            vec![LogEvent::RunFinished(goat2_contracts::RunFinished {
                run_id: caller.run_id.clone(),
                outcome: goat2_contracts::RunOutcome::Interrupted,
                stopped_by: None,
                reason: None,
                token_usage: None,
                model_unavailable: None,
            })],
        )
        .unwrap();
        drop(guard);
        let log = std::fs::read_to_string(
            dir.path()
                .join("threads")
                .join(thread.as_str())
                .join("goat.jsonl"),
        )
        .unwrap();
        assert!(log.contains("item.completed"), "missing cell row: {log}");
        assert!(log.find("item.completed").unwrap() < log.find("run.finished").unwrap());
    }

    #[tokio::test]
    async fn cancelled_in_flight_call_reports_unknown_outcome() {
        use crate::screen::app_port::{
            AppCallCtx, AppEngine, AppError, AppMethod, AppReadiness, AppReply,
        };
        struct BlockingApp(tokio::sync::Notify);
        #[async_trait::async_trait]
        impl AppEngine for BlockingApp {
            async fn readiness(&self, _: &ThreadId) -> AppReadiness {
                AppReadiness::Ready
            }
            async fn call(
                &self,
                _: AppCallCtx,
                _: AppMethod,
                _: serde_json::Value,
            ) -> Result<AppReply, AppError> {
                self.0.notify_one();
                std::future::pending().await
            }
        }
        crate::screen::test_support::ensure_helper();
        let app = Arc::new(BlockingApp(tokio::sync::Notify::new()));
        let (_dir, host, thread, caller) = test_host_with_app(Some(app.clone()));
        let worker = host.clone();
        let invoking = caller.clone();
        let task = tokio::spawn(async move {
            worker
                .screen_run(
                    &invoking,
                    serde_json::from_value(
                        serde_json::json!({"code":"return await screen.launch({name:'Example'})"}),
                    )
                    .unwrap(),
                    true,
                )
                .await
        });
        tokio::time::timeout(std::time::Duration::from_secs(10), app.0.notified())
            .await
            .unwrap();
        host.inner.screen.cancel(thread.as_str());
        let result = tokio::time::timeout(std::time::Duration::from_secs(10), task)
            .await
            .unwrap()
            .unwrap();
        let SurfaceResult::Ok { value, .. } = result else {
            panic!("unexpected result")
        };
        assert_eq!(value["error"]["code"], "unknown_outcome");
        assert_eq!(value["error"]["effectStarted"], true);
        assert_eq!(value["possiblyLandedCallIds"], serde_json::json!([1]));
    }

    /// G30: the screen_run tool's own registry example (registry.json screen.run, return 1) runs
    /// end to end and returns 1.
    #[tokio::test]
    async fn the_registry_example_cell_returns_its_value() {
        crate::screen::test_support::ensure_helper();
        let registry: serde_json::Value = serde_json::from_str(
            goat2_host_mcp_catalog::SOURCES
                .iter()
                .find(|s| s.name == "registry.json")
                .expect("registry.json source")
                .json,
        )
        .unwrap();
        let entry = registry
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["path"] == "screen.run")
            .expect("screen.run in the registry");
        let example = entry["examples"][0]["args"].clone();
        assert_eq!(example, serde_json::json!({"code":"return 1"}));
        let (_dir, host, _thread, caller) = test_host();
        let SurfaceResult::Ok { value, .. } = host
            .screen_run(&caller, serde_json::from_value(example).unwrap(), true)
            .await
        else {
            panic!("unexpected result")
        };
        assert_eq!(value["status"], "completed", "{value}");
        assert_eq!(value["value"], 1, "{value}");
    }

    /// P3-S (owner 2026-12-01): screen_run says whether tabs are ready, host_status follows the
    /// desktop's attachment, and nothing is ready without an attached desktop.
    #[tokio::test]
    async fn tabs_are_ready_only_while_a_desktop_is_attached() {
        use crate::api::WsHost;
        crate::screen::test_support::ensure_helper();
        let (_dir, host, _thread, caller) = test_host();
        let run = |host: Host, caller: Caller| async move {
            let SurfaceResult::Ok { value, .. } = host
                .screen_run(
                    &caller,
                    serde_json::from_value(serde_json::json!({"code":"1"})).unwrap(),
                    true,
                )
                .await
            else {
                panic!("unexpected result")
            };
            value["availability"].clone()
        };
        assert_eq!(
            run(host.clone(), caller.clone()).await,
            serde_json::json!([{"kind":"tab","available":false,"reason":"helper_unavailable"}])
        );
        assert!(!host.host_status().unwrap().screen_relay_ready);
        let mut status = host.watch_host_status().unwrap();
        status.borrow_and_update();
        let relay = host.inner.screen_relay.clone();
        relay.serve_for_tests();
        relay.set_environment("env".into());
        let desktop = crate::screen::relay::fake::FakeDesktop::attach(&relay, |_| None);
        assert!(status.has_changed().unwrap(), "attaching wakes host_status");
        assert!(host.host_status().unwrap().screen_relay_ready);
        assert_eq!(
            run(host.clone(), caller.clone()).await,
            serde_json::json!([{"kind":"tab","available":true}])
        );
        relay.detach(desktop.seq);
        assert!(!host.host_status().unwrap().screen_relay_ready);
    }

    #[tokio::test]
    async fn screen_run_availability_reports_phone_readiness_when_phone_engine_configured() {
        crate::screen::test_support::ensure_helper();
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
        let mut opts = HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "tok".into(),
            dir.path().display().to_string(),
        );
        let phone_engine = Arc::new(crate::screen::phone_port::Goat2PhoneEngine::new_default());
        opts.phone_engine = Some(phone_engine.clone());
        let fake = Arc::new(FakeEngine::new(FakeScript::default()));
        let stall = StallRecorder::open(dir.path()).unwrap();
        let host = Host::open(opts, store, fake, stall).unwrap();

        let card = create_thread(
            &host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::User,
                side_chat_of: None,
                title: "Phone availability test".into(),
                bot_id: None,
                parent: None,
                launched_by: None,
                engine: goat2_contracts::EngineConfig {
                    provider_instance_id: "codex".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "gpt-5.3-codex".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::ApprovalRequired,
                    cwd: dir.path().display().to_string(),
                    interaction_mode: None,
                },
                bot_work_kind: None,
            },
        )
        .unwrap();
        let run_id = RunId::new("run-phone-avail-1");
        host.runtime_update(&card.id, |rt| {
            rt.kind = Some(ThreadKind::User);
            rt.active_run = Some(run_id.clone());
            rt.session_alive = true;
            rt.process_generation = 1;
        });
        let caller = Caller {
            process_generation: 1,
            thread_id: card.id.clone(),
            run_id,
            kind: ThreadKind::User,
        };

        // Fail-closed by default (DenyAllPhonePolicy) -> available: false with reason.
        let SurfaceResult::Ok { value, .. } = host
            .screen_run(
                &caller,
                serde_json::from_value(serde_json::json!({"code": "return 1"})).unwrap(),
                true,
            )
            .await
        else {
            panic!("expected screen_run ok");
        };
        let avail = value["availability"]
            .as_array()
            .expect("availability array");
        let phone = avail
            .iter()
            .find(|e| e["kind"] == "phone")
            .expect("phone availability entry must be present");
        assert_eq!(phone["available"], serde_json::json!(false));
        assert!(phone["reason"].as_str().is_some_and(|s| !s.is_empty()));

        // Attach AllowAllPhonePolicy -> available: true.
        phone_engine.attach_access_policy(Arc::new(crate::screen::phone_port::AllowAllPhonePolicy));
        let SurfaceResult::Ok { value, .. } = host
            .screen_run(
                &caller,
                serde_json::from_value(serde_json::json!({"code": "return 2"})).unwrap(),
                true,
            )
            .await
        else {
            panic!("expected screen_run ok");
        };
        let avail = value["availability"]
            .as_array()
            .expect("availability array");
        let phone = avail
            .iter()
            .find(|e| e["kind"] == "phone")
            .expect("phone availability entry must be present");
        assert_eq!(
            phone,
            &serde_json::json!({"kind": "phone", "available": true})
        );
        host.shutdown().await;
    }

    /// W2-C S2-20 + S2-26: `screen_run` preserves rich cell receipts (`partial`, `journal`,
    /// `safety`, `windowsOpened`, `imageMetadata`, `hostErrors`, `hostErrorsMayHaveLanded`,
    /// error receipt fields) on both success and failure/partial outcomes, and documents
    /// `screen.cursor` in `SCREEN_TARGET_API`.
    #[tokio::test]
    async fn screen_run_preserves_rich_receipts_partial_journal_safety_windows_and_image_metadata()
    {
        use crate::screen::app_port::{AppImage, AppMethod, Effect, fake::FakeApp};
        crate::screen::test_support::ensure_helper();
        assert!(
            crate::mcp::SCREEN_TARGET_API
                .contains("cursor: { state(): Promise<object>; setEnabled(enabled: boolean): Promise<object> };"),
            "SCREEN_TARGET_API must document screen.cursor"
        );

        let png: Vec<u8> = vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H',
            b'D', b'R', 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x03, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, b'I', b'D', b'A', b'T', 0x08,
            0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D,
            0xB4, 0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
        ];
        let app = Arc::new(FakeApp::new());
        app.reply(
            AppMethod::BindApp,
            serde_json::json!({"pid": 42, "windowId": 7}),
            Effect::NotSent,
        );
        app.reply_with_image(
            AppMethod::Screenshot,
            serde_json::json!({
                "imageRef": "img-shot-1",
                "observationId": "obs-1",
                "regionId": "reg-1",
                "_observed": ["observed:window_opened:9001"]
            }),
            AppImage {
                image_ref: "img-shot-1".into(),
                mime_type: "image/png",
                bytes: png.clone(),
            },
            Effect::NotSent,
        );
        let (_dir, host, _thread, caller) = test_host_with_app(Some(app.clone()));

        // 1. Success path: preserves journal, windowsOpened, and imageMetadata.
        let SurfaceResult::Ok { value, images, .. } = host
            .screen_run(
                &caller,
                serde_json::from_value(serde_json::json!({
                    "code": "const a = await screen.app({window_id: 7}); return await a.screenshot();"
                }))
                .unwrap(),
                true,
            )
            .await
        else {
            panic!("expected Ok result");
        };
        assert_eq!(value["status"], "completed", "{value}");
        assert_eq!(images.len(), 1);
        assert_eq!(
            value["windowsOpened"],
            serde_json::json!([{"window_id": 9001}]),
            "{value}"
        );
        assert_eq!(
            value["imageMetadata"],
            serde_json::json!([{
                "imageRef": "img-shot-1",
                "mimeType": "image/png",
                "width": 2,
                "height": 3,
                "byteLen": png.len(),
            }]),
            "{value}"
        );
        assert_eq!(
            value["journal"].as_array().map(Vec::len),
            Some(2),
            "{value}"
        );

        // 2. Failure after an effecting call that may have landed: preserves partial, journal,
        //    safety.possibleCommit, hostErrors, and rich error fields.
        app.reply(
            AppMethod::BindApp,
            serde_json::json!({"pid": 42, "windowId": 7}),
            Effect::NotSent,
        );
        app.reply(
            AppMethod::GetAccessibilityTree,
            serde_json::json!({
                "observationId": "obs-2",
                "mode": "full",
                "indexedText": "[1] AXButton \"Send\"",
                "elements": [{"index": 1, "role": "AXButton", "name": "Send", "ref": {"targetId": "t", "observationId": "obs-2", "index": 1}}]
            }),
            Effect::NotSent,
        );
        app.reply(
            AppMethod::Click,
            serde_json::json!({"sent": true, "_observed": ["observed:window_opened:9002"]}),
            Effect::Started,
        );
        app.fail(AppMethod::TypeText, "downstream_boom", Effect::Unknown);

        let SurfaceResult::Ok { value, .. } = host
            .screen_run(
                &caller,
                serde_json::from_value(serde_json::json!({
                    "code": "const a = await screen.app({window_id: 7}); await a.observe(); await a.click(1); await a.type('hi');"
                }))
                .unwrap(),
                true,
            )
            .await
        else {
            panic!("expected Ok envelope for failed cell");
        };
        assert_eq!(value["status"], "failed", "{value}");
        assert_eq!(value["safety"]["possibleCommit"], true, "{value}");
        assert_eq!(value["error"]["effectStarted"], true, "{value}");
        assert_eq!(value["error"]["nothingSent"], false, "{value}");
        assert_eq!(value["error"]["safety"]["possibleCommit"], true, "{value}");
        assert!(
            value["partial"]
                .as_array()
                .is_some_and(|arr| arr.len() >= 2),
            "expected partial call receipts: {value}"
        );
        assert!(
            value["journal"]
                .as_array()
                .is_some_and(|arr| arr.len() == 4),
            "expected 4 journal entries: {value}"
        );
        assert_eq!(value["hostErrorsMayHaveLanded"], true, "{value}");
        assert!(
            value["hostErrors"]
                .as_array()
                .is_some_and(|arr| !arr.is_empty()),
            "{value}"
        );
        assert_eq!(
            value["windowsOpened"],
            serde_json::json!([{"window_id": 9002}]),
            "{value}"
        );
    }

    #[tokio::test]
    async fn host_initializes_screen_relay_with_local_environment_id_immediately() {
        use crate::screen::relay::TabPort;
        let (_dir, host, _thread, _caller) = test_host();
        let key = host
            .inner
            .screen_relay
            .thread_key(&ThreadId::new("t1"))
            .expect("screen_relay must have goat2-local environment set at host creation");
        assert_eq!(key.as_str(), "goat2-local:t1");
    }

    #[tokio::test]
    async fn screen_cell_does_not_follow_finished_run() {
        crate::screen::test_support::ensure_helper();
        let (dir, host, thread, caller) = test_host();
        host.append(
            &thread,
            vec![LogEvent::RunStarted(goat2_contracts::RunStarted {
                run_id: caller.run_id.clone(),
                input_ids: vec![],
                generation: 1,
                engine_ref: None,
            })],
        )
        .unwrap();
        let worker = host.clone();
        let invoking = caller.clone();
        let task = tokio::spawn(async move {
            worker
                .screen_run(
                    &invoking,
                    serde_json::from_value(serde_json::json!({"code":"while(true) {}"})).unwrap(),
                    true,
                )
                .await
        });
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                if matches!(
                    host.inner.screen.admit(thread.as_str()),
                    Err(crate::screen::supervisor::SupervisorError::PendingLimit)
                ) {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let guard = host.fence_lock(&thread).lock_owned().await;
        host.inner.screen.cancel(thread.as_str());
        host.runtime_update(&thread, |rt| rt.active_run = None);
        host.append(
            &thread,
            vec![LogEvent::RunFinished(goat2_contracts::RunFinished {
                run_id: caller.run_id.clone(),
                outcome: goat2_contracts::RunOutcome::Interrupted,
                stopped_by: None,
                reason: None,
                token_usage: None,
                model_unavailable: None,
            })],
        )
        .unwrap();
        drop(guard);
        let _ = task.await.unwrap();
        let log = std::fs::read_to_string(
            dir.path()
                .join("threads")
                .join(thread.as_str())
                .join("goat.jsonl"),
        )
        .unwrap();
        let tail = log.split("run.finished").last().unwrap();
        assert!(
            !tail.contains("item.completed"),
            "cell followed run.finished: {log}"
        );
    }

    #[tokio::test]
    async fn handoff_create_opens_secret_request_and_withdraw_closes_it_cleanly() {
        let (_dir, host, thread_id, caller) = test_host();

        // Open a secret request with clientRequestId and wait: false.
        let created = host
            .handoff_create(
                &caller,
                RequestSecretInput {
                    kind: Some(SecretRequestKindKnown::Login),
                    label: "GitHub sign-in".into(),
                    reason: "Sign in to check release status.".into(),
                    placeholder: None,
                    delivery: None,
                    origin: Some("https://github.com/login?next=/org".into()),
                    timeout_ms: Some(120_000),
                    client_request_id: Some("gh-login-1".into()),
                    wait: Some(false),
                },
            )
            .await;
        let handoff_id = match created {
            SurfaceResult::NeedsHuman { handoff, next, .. } => {
                assert_eq!(handoff.kind, "secret");
                assert_eq!(handoff.title, "GitHub sign-in");
                assert_eq!(handoff.state, "open");
                assert_eq!(handoff.target_path, "handoff.create");
                assert!(handoff.expires_at.is_some());
                assert_eq!(
                    next.as_ref().map(|n| (n.after.as_str(), n.path.as_str())),
                    Some(("input", "handoff.create"))
                );
                handoff.handoff_id
            }
            other => panic!("expected needs_human, got {other:?}"),
        };

        // Thread fold holds the open value-free secret request with normalized origin.
        let fold = host.inner.store.fold(&thread_id).unwrap();
        assert_eq!(fold.open_requests.len(), 1);
        let opened = &fold.open_requests[0];
        assert_eq!(opened.request_id.as_str(), handoff_id);
        assert_eq!(opened.kind, RequestKind::Secret);
        let secret = opened.secret.as_ref().expect("secret metadata present");
        assert_eq!(secret.site_origin.as_deref(), Some("https://github.com"));

        // Repeating with the same clientRequestId and matching args returns the same open request
        // without duplicating.
        let repeat = host
            .handoff_create(
                &caller,
                RequestSecretInput {
                    kind: Some(SecretRequestKindKnown::Login),
                    label: "GitHub sign-in".into(),
                    reason: "Sign in to check release status.".into(),
                    placeholder: None,
                    delivery: None,
                    origin: Some("https://github.com".into()),
                    timeout_ms: Some(120_000),
                    client_request_id: Some("gh-login-1".into()),
                    wait: Some(false),
                },
            )
            .await;
        match repeat {
            SurfaceResult::NeedsHuman { handoff, .. } => {
                assert_eq!(handoff.handoff_id, handoff_id);
            }
            other => panic!("expected deduplicated needs_human, got {other:?}"),
        }
        assert_eq!(
            host.inner
                .store
                .fold(&thread_id)
                .unwrap()
                .open_requests
                .len(),
            1
        );

        // Repeating with the same clientRequestId but different arguments while open returns
        // Conflict / idempotency_mismatch.
        let open_mismatch = host
            .handoff_create(
                &caller,
                RequestSecretInput {
                    kind: Some(SecretRequestKindKnown::Login),
                    label: "Different secret label".into(),
                    reason: "Sign in to check release status.".into(),
                    placeholder: None,
                    delivery: None,
                    origin: Some("https://github.com".into()),
                    timeout_ms: Some(120_000),
                    client_request_id: Some("gh-login-1".into()),
                    wait: Some(false),
                },
            )
            .await;
        match open_mismatch {
            SurfaceResult::Error { error } => {
                assert_eq!(error.code, ErrorCode::Conflict);
                assert_eq!(error.reason, "idempotency_mismatch");
            }
            other => panic!("expected idempotency_mismatch on open mismatch, got {other:?}"),
        }

        // Another thread cannot withdraw this thread's open handoff.
        let other_card = create_thread(
            &host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::User,
                side_chat_of: None,
                title: "Other thread".into(),
                bot_id: None,
                parent: None,
                launched_by: None,
                engine: goat2_contracts::EngineConfig {
                    interaction_mode: None,
                    provider_instance_id: "codex".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "gpt-5.3-codex".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::ApprovalRequired,
                    cwd: host.inner.opts.default_cwd.clone(),
                },
                bot_work_kind: None,
            },
        )
        .unwrap();
        let other_run = RunId::new("run_other_1");
        host.runtime_update(&other_card.id, |rt| {
            rt.kind = Some(ThreadKind::User);
            rt.active_run = Some(other_run.clone());
            rt.session_alive = true;
            rt.process_generation = 1;
        });
        let other_caller = Caller {
            process_generation: 1,
            thread_id: other_card.id.clone(),
            run_id: other_run,
            kind: ThreadKind::User,
        };
        let cross_thread = host
            .handoff_withdraw(
                &other_caller,
                HandoffWithdrawArgs {
                    handoff_id: handoff_id.clone(),
                },
            )
            .await;
        match cross_thread {
            SurfaceResult::Error { error } => {
                assert_eq!(error.code, ErrorCode::NotFound);
                assert_eq!(error.reason, "not_found");
            }
            other => panic!("expected not_found on cross-thread withdraw, got {other:?}"),
        }
        assert_eq!(
            host.inner
                .store
                .fold(&thread_id)
                .unwrap()
                .open_requests
                .len(),
            1
        );

        // Withdrawing closes the open request with RequestOutcome::Withdrawn.
        let withdrawn = host
            .handoff_withdraw(
                &caller,
                HandoffWithdrawArgs {
                    handoff_id: handoff_id.clone(),
                },
            )
            .await;
        match withdrawn {
            SurfaceResult::Ok { value, .. } => {
                assert_eq!(value["handoff"]["handoffId"], handoff_id);
                assert_eq!(value["handoff"]["kind"], "secret");
                assert_eq!(value["handoff"]["state"], "cancelled");
                assert_eq!(value["handoff"]["targetPath"], "handoff.create");
            }
            other => panic!("expected ok withdrawal, got {other:?}"),
        }
        assert!(
            host.inner
                .store
                .fold(&thread_id)
                .unwrap()
                .open_requests
                .is_empty()
        );

        // Second withdrawal fails with Conflict (matching v1 Handoffs.withdraw).
        let again = host
            .handoff_withdraw(
                &caller,
                HandoffWithdrawArgs {
                    handoff_id: handoff_id.clone(),
                },
            )
            .await;
        match again {
            SurfaceResult::Error { error } => {
                assert_eq!(error.code, ErrorCode::Conflict);
                assert_eq!(error.reason, "conflict");
            }
            other => panic!("expected conflict on second withdraw, got {other:?}"),
        }

        // Repeating handoff.create with the withdrawn clientRequestId and mismatched args fails
        // with Conflict / idempotency_mismatch.
        let resolved_mismatch = host
            .handoff_create(
                &caller,
                RequestSecretInput {
                    kind: None,
                    label: "GitHub sign-in".into(),
                    reason: "Sign in to check release status.".into(),
                    placeholder: None,
                    delivery: None,
                    origin: None,
                    timeout_ms: None,
                    client_request_id: Some("gh-login-1".into()),
                    wait: Some(false),
                },
            )
            .await;
        match resolved_mismatch {
            SurfaceResult::Error { error } => {
                assert_eq!(error.code, ErrorCode::Conflict);
                assert_eq!(error.reason, "idempotency_mismatch");
            }
            other => panic!("expected idempotency_mismatch on resolved mismatch, got {other:?}"),
        }

        // Repeating handoff.create with the withdrawn clientRequestId and matching args reports
        // cancelled.
        let after = host
            .handoff_create(
                &caller,
                RequestSecretInput {
                    kind: Some(SecretRequestKindKnown::Login),
                    label: "GitHub sign-in".into(),
                    reason: "Sign in to check release status.".into(),
                    placeholder: None,
                    delivery: None,
                    origin: Some("https://github.com/login".into()),
                    timeout_ms: None,
                    client_request_id: Some("gh-login-1".into()),
                    wait: Some(false),
                },
            )
            .await;
        match after {
            SurfaceResult::Ok { value, .. } => {
                assert_eq!(value["status"], "cancelled");
            }
            other => panic!("expected cancelled status, got {other:?}"),
        }

        // Verify the persisted log has RequestOpened(Secret) and RequestResolved(Withdrawn).
        let lines = host.inner.store.read_after(&thread_id, 0).unwrap();
        assert!(lines.iter().any(|l| matches!(
            &l.event,
            LogEvent::RequestResolved(r)
                if r.request_id.as_str() == handoff_id && r.outcome == RequestOutcome::Withdrawn
        )));
    }

    #[tokio::test]
    async fn handoff_validation_and_withdraw_guards_match_v1() {
        let (_dir, host, thread_id, caller) = test_host();

        // wait:false without clientRequestId is refused.
        let no_key = host
            .handoff_create(
                &caller,
                RequestSecretInput {
                    kind: None,
                    label: "Webhook secret".into(),
                    reason: "Verify payloads.".into(),
                    placeholder: None,
                    delivery: None,
                    origin: None,
                    timeout_ms: None,
                    client_request_id: None,
                    wait: Some(false),
                },
            )
            .await;
        assert!(matches!(
            no_key,
            SurfaceResult::Error { error } if error.code == ErrorCode::InvalidRequest
        ));

        // Login without origin is refused.
        let login_no_origin = host
            .handoff_create(
                &caller,
                RequestSecretInput {
                    kind: Some(SecretRequestKindKnown::Login),
                    label: "Site login".into(),
                    reason: "Sign in.".into(),
                    placeholder: None,
                    delivery: None,
                    origin: None,
                    timeout_ms: None,
                    client_request_id: None,
                    wait: None,
                },
            )
            .await;
        assert!(matches!(
            login_no_origin,
            SurfaceResult::Error { error } if error.code == ErrorCode::InvalidRequest
        ));

        // origin + delivery:file is refused.
        let origin_and_file = host
            .handoff_create(
                &caller,
                RequestSecretInput {
                    kind: None,
                    label: "Token".into(),
                    reason: "Auth.".into(),
                    placeholder: None,
                    delivery: Some(RequestSecretDelivery::File),
                    origin: Some("https://example.com".into()),
                    timeout_ms: None,
                    client_request_id: None,
                    wait: None,
                },
            )
            .await;
        assert!(matches!(
            origin_and_file,
            SurfaceResult::Error { error } if error.code == ErrorCode::InvalidRequest
        ));

        // Non-http(s) origin is refused and never echoed in the error message.
        let canary = "ftp://CANARY-SECRET-NEVER-ECHO@example.com";
        let bad_origin = host
            .handoff_create(
                &caller,
                RequestSecretInput {
                    kind: None,
                    label: "Token".into(),
                    reason: "Auth.".into(),
                    placeholder: None,
                    delivery: None,
                    origin: Some(canary.into()),
                    timeout_ms: None,
                    client_request_id: None,
                    wait: None,
                },
            )
            .await;
        match bad_origin {
            SurfaceResult::Error { error } => {
                assert_eq!(error.code, ErrorCode::InvalidRequest);
                assert!(!error.message.contains("CANARY-SECRET-NEVER-ECHO"));
            }
            other => panic!("expected invalid_request, got {other:?}"),
        }

        // Browser/desktop RequestKind::Handoff cannot be withdrawn via handoff.withdraw.
        let browser_handoff = RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            computer_use_app: None,
            opened_at: None,
            request_id: RequestId::new("ho_browser_1"),
            run_id: None,
            item_id: None,
            kind: RequestKind::Handoff,
            summary: "Finish sign-in".into(),
            context: None,
            options: None,
            recommended: None,
            item: None,
            origin: None,
            expires_at: None,
            secret: None,
            handoff: Some(RequestHandoff {
                target: HandoffTarget::Known(HandoffTargetKnown::Browser {
                    tab_id: HandoffTargetId::parse("tab-1").unwrap(),
                }),
                title: HandoffTitle::parse("Finish a step in Sign in").unwrap(),
                location: HandoffLocation::parse("The agent's browser tab").unwrap(),
            }),
            code_cell_approval: None,
        };
        host.append(&thread_id, vec![LogEvent::RequestOpened(browser_handoff)])
            .unwrap();
        let refused_browser = host
            .handoff_withdraw(
                &caller,
                HandoffWithdrawArgs {
                    handoff_id: "ho_browser_1".into(),
                },
            )
            .await;
        assert!(matches!(
            refused_browser,
            SurfaceResult::Error { error }
                if error.code == ErrorCode::InvalidRequest && error.reason == "invalid_request"
        ));

        // Unknown handoffId returns NotFound.
        let missing = host
            .handoff_withdraw(
                &caller,
                HandoffWithdrawArgs {
                    handoff_id: "sec_missing".into(),
                },
            )
            .await;
        assert!(matches!(
            missing,
            SurfaceResult::Error { error }
                if error.code == ErrorCode::NotFound && error.reason == "not_found"
        ));
    }
}

fn fork_worktree_options(
    workspace: Option<crate::api::ForkWorkspace>,
) -> Option<goat2_contracts::ForkWorktreeOptions> {
    match workspace {
        None | Some(crate::api::ForkWorkspace::Current) => None,
        Some(crate::api::ForkWorkspace::Worktree {
            include_uncommitted,
        }) => Some(goat2_contracts::ForkWorktreeOptions {
            include_uncommitted: include_uncommitted.unwrap_or(true),
        }),
    }
}

#[cfg(test)]
mod fork_workspace_tests {
    use super::fork_worktree_options;
    use crate::api::ForkWorkspace;

    #[test]
    fn maps_workspace_options() {
        assert!(fork_worktree_options(None).is_none());
        assert!(fork_worktree_options(Some(ForkWorkspace::Current)).is_none());
        for (input, expected) in [(None, true), (Some(true), true), (Some(false), false)] {
            let options = fork_worktree_options(Some(ForkWorkspace::Worktree {
                include_uncommitted: input,
            }))
            .unwrap();
            assert_eq!(options.include_uncommitted, expected);
        }
    }
}

/// The child's provider, model and options (v1 OrchestratorMcpService.resolveTarget,
/// OrchestratorMcpService.ts:796-923, ProviderConstraints.ts:9-34, ModelSelectionValidation.ts,
/// antigravityDelegatedModel.ts and modelOptionOverrides.ts @ 916b5ccc1b2).
/// Without `target.providerInstanceId` the child inherits this thread's instance, and a model
/// another provider lists is refused (G9c: it would run under the wrong driver). With one, the
/// child runs there, and an unknown one is `provider_unavailable`. Named or inherited, an
/// instance that cannot run (turned off, not installed, in error, signed out) is refused as
/// `provider_unavailable`. The model defaults to this thread's
/// on the same instance, else the instance's first listed model; one the instance's list does not
/// hold (slug or alias) is `model_unavailable` (an instance with no list yet takes any id). An
/// Antigravity `<family>-<thinking>` id becomes the family model with that thinking option.
/// Options inherit only on the same instance and model; each requested id replaces its
/// inherited value, others stay, an empty list clears them; options the model's descriptors do
/// not allow are refused as `invalid_request`.
#[allow(clippy::result_large_err)] // reason: the error is the SurfaceResult handed back to the MCP caller unchanged
fn child_selection(
    host: &Host,
    parent: &goat2_contracts::ThreadCard,
    args: &ThreadStartMcpInput,
) -> Result<goat2_contracts::ModelSelection, Box<SurfaceResult>> {
    use goat2_contracts::{
        ProviderOptionDescriptor, ProviderOptionSelection, ProviderOptionSelectionValue,
    };
    let invalid =
        |message: String| Box::new(err(ErrorCode::InvalidRequest, "invalid_params", message));
    let unavailable = |reason: &str, message: String| {
        Box::new(SurfaceResult::err(
            ErrorCode::Unavailable,
            reason,
            message,
            false,
        ))
    };
    let target = args
        .target
        .clone()
        .unwrap_or_else(crate::api::thread_start_target);
    if args.model.is_some() && target.model.is_some() {
        return Err(invalid(
            "Name the model once: target.model (model is its older spelling).".into(),
        ));
    }
    let requested_model = target.model.clone().or_else(|| args.model.clone());
    // v1 TrimmedNonEmptyString (orchestratorMcp.ts:153).
    if requested_model
        .as_deref()
        .is_some_and(|m| m.trim().is_empty())
    {
        return Err(invalid("target.model is empty.".into()));
    }
    let requested_options = target.options.as_ref().map(|o| match o {
        goat2_contracts::ThreadStartMcpOptions::List(list) => list.clone(),
        goat2_contracts::ThreadStartMcpOptions::Map(map) => map
            .iter()
            .map(|(id, value)| ProviderOptionSelection {
                id: id.clone(),
                value: value.clone(),
            })
            .collect(),
    });
    let inherited = &parent.engine.model_selection;
    let own = parent.engine.provider_instance_id.to_string();
    let explicit = target.provider_instance_id.is_some();
    let wanted = target
        .provider_instance_id
        .clone()
        .unwrap_or_else(|| own.clone());
    if !explicit
        && let Some(model) = &requested_model
        && let Some(other) = host.inner.providers.model_elsewhere(&own, model)
    {
        let (own, theirs) = crate::core::commands::provider_names(host, &own, &other);
        return Err(Box::new(err(
            ErrorCode::InvalidRequest,
            "model_provider",
            format!(
                "This thread runs on {own}, and {model} is a {theirs} model. Omit model to give the child this thread's model, or name its provider with target.providerInstanceId."
            ),
        )));
    }
    let entry = host.inner.providers.current().and_then(|list| {
        list.into_iter()
            .find(|e| e.instance_id.to_string() == wanted)
    });
    // v1 checks the instance's constraints whether named or inherited (:842-869). An inherited
    // instance without a saved record is a built-in one, so only a named one must exist.
    let instance = host.inner.providers.instance(&wanted);
    if explicit && instance.is_none() {
        return Err(unavailable(
            "provider_unavailable",
            format!("Provider instance {wanted} is not registered."),
        ));
    }
    {
        let mut constraints = Vec::new();
        if instance.as_ref().is_some_and(|i| !i.enabled)
            || entry.as_ref().is_some_and(|e| !e.enabled)
        {
            constraints.push("Provider instance is disabled.".to_owned());
        } else if let Some(entry) = &entry {
            if !entry.probe.installed {
                constraints.push("Provider executable is not installed.".to_owned());
            }
            if matches!(
                entry.probe.status,
                goat2_contracts::ServerProviderState::Error
                    | goat2_contracts::ServerProviderState::Disabled
            ) {
                constraints.push(entry.probe.message.clone().unwrap_or_else(|| {
                    format!(
                        "Provider status is {}.",
                        serde_json::to_value(entry.probe.status)
                            .ok()
                            .and_then(|v| v.as_str().map(str::to_owned))
                            .unwrap_or_default()
                    )
                }));
            }
            if entry.probe.auth.status == goat2_contracts::ServerProviderAuthStatus::Unauthenticated
            {
                constraints.push("Provider is not authenticated.".to_owned());
            }
        }
        if !constraints.is_empty() {
            return Err(unavailable(
                "provider_unavailable",
                format!(
                    "Provider {wanted} cannot run a child task: {}",
                    constraints.join(" ")
                ),
            ));
        }
    }
    let models: &[goat2_contracts::ServerProviderModel] =
        entry.as_ref().map_or(&[], |e| e.probe.models.as_slice());
    let advertised = |model: &str| {
        models.iter().find(|m| m.slug == model).or_else(|| {
            models.iter().find(|m| {
                m.aliases
                    .as_ref()
                    .is_some_and(|a| a.iter().any(|alias| alias.eq_ignore_ascii_case(model)))
            })
        })
    };
    let descriptors = |model: &str| {
        advertised(model)
            .and_then(|m| m.capabilities.as_ref())
            .and_then(|c| c.option_descriptors.clone())
    };
    // v1 antigravityDelegatedModel: "<family>-<thinking>" on Antigravity is the family model with
    // its reasoning option set.
    let mut thinking: Option<ProviderOptionSelection> = None;
    let mut model = requested_model.clone();
    if let (Some(name), Some(entry)) = (&requested_model, &entry)
        && entry.driver == "antigravity"
        && advertised(name).is_none()
        && let Some((family, value)) = name.rsplit_once('-')
        && let Some(id) = descriptors(family).and_then(|d| {
            d.into_iter().find_map(|d| match d {
                ProviderOptionDescriptor::Select {
                    id, options, role, ..
                } if role == Some(goat2_contracts::ProviderOptionRole::Reasoning)
                    && options.iter().any(|c| c.id == value) =>
                {
                    Some(id)
                }
                _ => None,
            })
        })
    {
        thinking = Some(ProviderOptionSelection {
            id,
            value: ProviderOptionSelectionValue::Text(value.to_owned()),
        });
        model = Some(family.to_owned());
    }
    let same = wanted == own;
    let model = match model {
        Some(model) => {
            // v1 refuses a model the instance's list lacks, named or inherited (:888-897).
            if !models.is_empty() && advertised(&model).is_none() {
                return Err(unavailable(
                    "model_unavailable",
                    format!(
                        "Model {} is not advertised by provider {wanted}.",
                        requested_model.as_deref().unwrap_or(&model)
                    ),
                ));
            }
            model
        }
        None if same => inherited.model.clone(),
        None => match models.first() {
            Some(first) => first.slug.clone(),
            None => {
                return Err(unavailable(
                    "model_unavailable",
                    format!("Provider {wanted} has no model available for inheritance."),
                ));
            }
        },
    };
    let model_descriptors = descriptors(&model);
    if let Some(requested) = &requested_options {
        let mut problems = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for selection in requested {
            if !seen.insert(selection.id.clone()) {
                problems.push(format!(
                    "Option {} was specified more than once.",
                    selection.id
                ));
                continue;
            }
            let Some(list) = &model_descriptors else {
                continue;
            };
            match list.iter().find(|d| descriptor_id(d) == selection.id) {
                None => problems.push(format!(
                    "Unknown option {}; supported options: {}.",
                    selection.id,
                    if list.is_empty() {
                        "none".to_owned()
                    } else {
                        list.iter()
                            .map(descriptor_id)
                            .collect::<Vec<_>>()
                            .join(", ")
                    }
                )),
                Some(ProviderOptionDescriptor::Boolean { .. })
                    if !matches!(selection.value, ProviderOptionSelectionValue::Flag(_)) =>
                {
                    problems.push(format!("Option {} expects a boolean value.", selection.id));
                }
                Some(ProviderOptionDescriptor::Select { options, .. }) if !matches!(&selection.value, ProviderOptionSelectionValue::Text(v) if options.iter().any(|c| &c.id == v)) =>
                {
                    problems.push(format!(
                        "Option {} must be one of: {}.",
                        selection.id,
                        options
                            .iter()
                            .map(|c| c.id.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
                Some(_) => {}
            }
        }
        if !problems.is_empty() {
            return Err(invalid(format!(
                "Model {model} on provider {wanted} rejected options: {}",
                problems.join(" ")
            )));
        }
    }
    // Options inherit only for the same instance and model (v1 inheritsOptions), filtered to
    // ids the model still knows (knownOptions).
    let canonical = |m: &str| advertised(m).map_or(m.to_owned(), |a| a.slug.clone());
    let inherits = same && canonical(&model) == canonical(&inherited.model);
    let base = if inherits {
        inherited
            .options
            .clone()
            .map(|list| match &model_descriptors {
                Some(d) => list
                    .into_iter()
                    .filter(|o| d.iter().any(|x| descriptor_id(x) == o.id))
                    .collect(),
                None => list,
            })
    } else {
        None
    };
    let base = match (&thinking, &requested_options) {
        (Some(t), r) if r.as_ref().is_none_or(|r| !r.is_empty()) => {
            override_options(base, Some(vec![t.clone()]))
        }
        _ => base,
    };
    let options = override_options(base, requested_options.clone());
    // Plan-mode callers can never escalate a child out of Plan mode by clearing options,
    // overriding a Plan option to non-Plan, or switching to a model/provider that drops Plan.
    let options = if host.is_thread_in_plan_mode(&parent.id) {
        if requested_options
            .as_ref()
            .is_some_and(|req| crate::core::options_drop_plan_mode(req))
        {
            return Err(Box::new(
                crate::core::interaction_mode_escalation_denied_error("Child task"),
            ));
        }
        let child_runtime_mode = crate::core::commands::start_runtime_mode(
            args.runtime_mode.clone(),
            Some(&parent.engine.runtime_mode),
        );
        let candidate = goat2_contracts::ModelSelection {
            instance_id: wanted.clone().into(),
            model: model.clone(),
            options: options.clone(),
        };
        if requested_options.as_ref().is_some_and(Vec::is_empty)
            || parent.engine.interaction_mode.is_some()
            || crate::core::is_plan_mode_selection(&child_runtime_mode, &candidate)
        {
            options
        } else {
            let plan_opts = crate::core::plan_mode_options_of(parent);
            if plan_opts.is_empty() {
                options
            } else {
                override_options(options, Some(plan_opts))
            }
        }
    } else {
        options
    };
    Ok(goat2_contracts::ModelSelection {
        instance_id: wanted.into(),
        model,
        options,
    })
}

/// A delegated child that never got its first input and was settled `not_started`: the
/// parent's last word on it is that report, or the child's own preparation failed with no input
/// ever accepted (the orphan watchdog and a restart write that before the parent hears of it).
fn settled_not_started(
    host: &Host,
    parent_log: &[goat2_contracts::LogLine],
    child: &ThreadId,
) -> Option<ChildOutcome> {
    let store = &host.inner.store;
    let card = store.card(child)?;
    let cursor = goat2_contracts::ThreadCursor {
        epoch: card.epoch.clone(),
        seq: store.last_seq(child).unwrap_or(card.applied_seq),
    };
    let last_word = parent_log.iter().rev().find_map(|l| match &l.event {
        LogEvent::ChildStarted(c) if &c.child_thread_id == child => Some(None),
        LogEvent::ChildReported(r) if &r.child_thread_id == child => Some(Some(r)),
        _ => None,
    });
    if let Some(Some(reported)) = last_word
        && reported.status == goat2_contracts::ChildResultStatus::NotStarted
    {
        return Some(ChildOutcome {
            child_thread_id: child.clone(),
            child_run_id: None,
            status: goat2_contracts::ChildResultStatus::NotStarted,
            summary: reported.summary.clone(),
            cursor,
        });
    }
    let failed = card
        .workspace
        .is_some_and(|w| w.preparation == Some(goat2_contracts::WorktreePreparation::Failed));
    (failed && store.fold(child).is_some_and(|f| f.counters.inputs == 0)).then(|| ChildOutcome {
        child_thread_id: child.clone(),
        child_run_id: None,
        status: goat2_contracts::ChildResultStatus::NotStarted,
        summary: "Child did not start: its workspace preparation failed before its first message."
            .into(),
        cursor,
    })
}

/// A child whose first input was refused never got its task: it must not stay running for its
/// parent (P0-03.3 orphaned children, GOAT 1 #3599). Its waiters go and the parent records it as
/// not started; a keyed retry of the same call registers it again before resending.
fn record_child_not_started(host: &Host, parent: &ThreadId, child: &ThreadCard, refusal: &str) {
    host.detach_child_waiters(&child.id);
    let reported = goat2_contracts::ChildReported {
        child_thread_id: child.id.clone(),
        child_run_id: None,
        status: goat2_contracts::ChildResultStatus::NotStarted,
        summary: goat2_contracts::text::clamp_bytes(
            &format!("Child did not start: its first message was refused: {refusal}"),
            goat2_contracts::limits::CHILD_SUMMARY_MAX_BYTES,
        ),
        child_cursor: goat2_contracts::ThreadCursor {
            epoch: child.epoch.clone(),
            seq: host.inner.store.last_seq(&child.id).unwrap_or(0),
        },
    };
    if let Err(error) = host.append(parent, vec![LogEvent::ChildReported(reported)]) {
        tracing::warn!(child = %child.id, %error, "could not record a child that did not start");
    }
}

/// Prefix the child task prompt with its delegated role, matching GOAT 1
/// (`apps/server/src/mcp/OrchestratorMcpService.ts:875-879`).
/// A child's first-input attachments (lane AT) uploaded into it under the start's scope, so a
/// replay of the same start finds the uploads it made.
async fn upload_start_attachments(
    host: &Host,
    caller: &Caller,
    child: &ThreadId,
    admitted: Vec<crate::assets::agent_files::AdmittedFile>,
) -> Result<Vec<goat2_contracts::ChatAttachment>, SurfaceResult> {
    if admitted.is_empty() {
        return Ok(Vec::new());
    }
    crate::mcp::agent_attachments::upload_into(
        host,
        Some(child),
        admitted,
        &format!("agent:{}:start:{child}", caller.thread_id),
    )
    .await
}

pub(crate) fn task_with_role_prefix(
    task: &str,
    role: Option<goat2_contracts::ThreadStartMcpRole>,
) -> String {
    use goat2_contracts::ThreadStartMcpRole as Role;
    let role_str = match role {
        None | Some(Role::General) => return task.to_owned(),
        Some(Role::Implementation) => "implementation",
        Some(Role::Research) => "research",
        Some(Role::Review) => "review",
        Some(Role::Design) => "design",
        Some(Role::Test) => "test",
    };
    format!("Act as the {role_str} sub-agent for this task.\n\n{task}")
}

fn child_worktree_strategy(
    parent: Option<&goat2_contracts::ThreadCard>,
) -> goat2_contracts::WorkspaceStrategy {
    let base_ref = parent
        .and_then(|p| p.workspace.as_ref())
        .and_then(|w| w.branch.as_deref().or(w.base_ref.as_deref()))
        .and_then(goat2_contracts::GitRefName::parse)
        .unwrap_or_else(|| goat2_contracts::GitRefName::parse("HEAD").expect("HEAD is valid"));
    goat2_contracts::WorkspaceStrategy::Worktree {
        base_ref,
        branch: None,
        start_from_origin: Some(false),
        submodules: None,
    }
}

/// thread.start's started value (C5-41 ThreadStartMcpStarted) for a child card; options are
/// left out when the child has none.
fn started_json(child: &goat2_contracts::ThreadCard, mode: Option<StartMode>) -> serde_json::Value {
    let started = goat2_contracts::ThreadStartMcpStarted {
        child_thread_id: child.id.to_string(),
        title: child.title.clone(),
        link: format!("[{}](goat-thread://v1/{})", child.title, child.id),
        provider_instance_id: Some(child.engine.provider_instance_id.to_string()),
        model: Some(child.engine.model_selection.model.clone()),
        options: child
            .engine
            .model_selection
            .options
            .clone()
            .filter(|o| !o.is_empty()),
        runtime_mode: Some(child.engine.runtime_mode.clone()),
        mode,
    };
    serde_json::to_value(started).unwrap_or(serde_json::Value::Null)
}

fn descriptor_id(d: &goat2_contracts::ProviderOptionDescriptor) -> String {
    match d {
        goat2_contracts::ProviderOptionDescriptor::Select { id, .. }
        | goat2_contracts::ProviderOptionDescriptor::Boolean { id, .. } => id.clone(),
    }
}

/// v1 overrideOptionSelections (modelOptionOverrides.ts): each requested id replaces its
/// inherited value, other inherited values stay, and an empty request clears them.
fn override_options(
    inherited: Option<Vec<goat2_contracts::ProviderOptionSelection>>,
    requested: Option<Vec<goat2_contracts::ProviderOptionSelection>>,
) -> Option<Vec<goat2_contracts::ProviderOptionSelection>> {
    let Some(requested) = requested else {
        return inherited;
    };
    let mut out = if requested.is_empty() {
        Vec::new()
    } else {
        inherited.unwrap_or_default()
    };
    for selection in requested {
        match out.iter_mut().find(|o| o.id == selection.id) {
            Some(slot) => *slot = selection,
            None => out.push(selection),
        }
    }
    Some(out)
}

const THREAD_LIST_DEFAULT_LIMIT: u32 = 20;
const THREAD_LIST_MAX_LIMIT: u32 = 100;
/// Per-page serialized JSON budget for `thread.read` lines so one page of large messages
/// paginates cleanly instead of hitting the outbound MCP byte cap.
const THREAD_READ_PAGE_MAX_BYTES: usize = 24 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ThreadListCursor {
    updated_at: String,
    id: String,
}

fn thread_card_order(
    updated_at: &str,
    id: &str,
    other_updated_at: &str,
    other_id: &str,
) -> std::cmp::Ordering {
    other_updated_at
        .cmp(updated_at)
        .then_with(|| id.cmp(other_id))
}

fn sort_and_filter_thread_cards(
    mut cards: Vec<ThreadCard>,
    after: Option<&ThreadListCursor>,
) -> Vec<ThreadCard> {
    cards.sort_by(|a, b| {
        thread_card_order(&a.updated_at, a.id.as_str(), &b.updated_at, b.id.as_str())
    });
    if let Some(cursor) = after {
        cards.retain(|card| {
            thread_card_order(
                &cursor.updated_at,
                &cursor.id,
                &card.updated_at,
                card.id.as_str(),
            ) == std::cmp::Ordering::Less
        });
    }
    cards
}

#[cfg(test)]
fn paginate_thread_cards(
    cards: Vec<ThreadCard>,
    limit: usize,
    after: Option<&ThreadListCursor>,
) -> (Vec<ThreadCard>, bool, Option<String>) {
    let mut cards = sort_and_filter_thread_cards(cards, after);
    let truncated = cards.len() > limit;
    cards.truncate(limit);
    let next_cursor = truncated
        .then(|| {
            cards.last().map(|card| {
                serde_json::to_string(&ThreadListCursor {
                    updated_at: card.updated_at.clone(),
                    id: card.id.as_str().to_owned(),
                })
                .expect("thread list cursor serialization")
            })
        })
        .flatten();
    (cards, truncated, next_cursor)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThreadReadView {
    Default,
    Messages,
    Activity,
    Summary,
}

impl ThreadReadView {
    fn as_str(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::Messages => Some("messages"),
            Self::Activity => Some("activity"),
            Self::Summary => Some("summary"),
        }
    }
}

fn is_message_view_event(event: &LogEvent) -> bool {
    match event {
        LogEvent::InputAccepted(_) | LogEvent::UserNotified(_) | LogEvent::ChildReported(_) => true,
        LogEvent::ItemCompleted(ic) => matches!(
            ic.item.body,
            goat2_contracts::TurnItemBody::UserMessage { .. }
                | goat2_contracts::TurnItemBody::AssistantMessage { .. }
                | goat2_contracts::TurnItemBody::ProposedPlan { .. }
        ),
        _ => false,
    }
}

fn is_activity_view_event(event: &LogEvent) -> bool {
    match event {
        LogEvent::RunStarted(_)
        | LogEvent::RunFinished(_)
        | LogEvent::RequestOpened(_)
        | LogEvent::RequestResolved(_)
        | LogEvent::ChildReported(_)
        | LogEvent::ThreadChanged(_) => true,
        LogEvent::ItemCompleted(ic) => !matches!(
            ic.item.body,
            goat2_contracts::TurnItemBody::UserMessage { .. }
                | goat2_contracts::TurnItemBody::AssistantMessage { .. }
        ),
        _ => false,
    }
}

fn log_event_run_id(event: &LogEvent) -> Option<goat2_contracts::RunId> {
    match event {
        LogEvent::RunStarted(e) => Some(e.run_id.clone()),
        LogEvent::RunAccepted(e) => Some(e.run_id.clone()),
        LogEvent::RunFinished(e) => Some(e.run_id.clone()),
        LogEvent::ItemCompleted(e) => Some(e.run_id.clone()),
        LogEvent::RequestOpened(e) => e.run_id.clone(),
        LogEvent::UserNotified(e) => e.run_id.clone(),
        _ => None,
    }
}

fn truncate_log_line_text(line: &mut goat2_contracts::LogLine, max_chars: usize) {
    match &mut line.event {
        LogEvent::InputAccepted(i) => {
            i.text = clamp_chars(&i.text, max_chars);
        }
        LogEvent::UserNotified(u) => {
            u.text = clamp_chars(&u.text, max_chars);
        }
        LogEvent::ChildReported(c) => {
            c.summary = clamp_chars(&c.summary, max_chars);
        }
        LogEvent::ItemCompleted(ic) => match &mut ic.item.body {
            goat2_contracts::TurnItemBody::UserMessage { text, .. }
            | goat2_contracts::TurnItemBody::AssistantMessage { text, .. }
            | goat2_contracts::TurnItemBody::Reasoning { text, .. } => {
                *text = clamp_chars(text, max_chars);
            }
            goat2_contracts::TurnItemBody::ProposedPlan { markdown, .. } => {
                *markdown = clamp_chars(markdown, max_chars);
            }
            goat2_contracts::TurnItemBody::CommandExecution { input, output, .. } => {
                *input = clamp_chars(input, max_chars);
                if let Some(out) = output {
                    *out = clamp_chars(out, max_chars);
                }
            }
            _ => {}
        },
        _ => {}
    }
}

/// Trim oldest lines from the front of an ascending `thread.read` page so the kept tail stays
/// within `max_bytes` while always preserving at least the newest 1 line for forward progress.
/// Returns `(kept_lines, trimmed_any)`.
fn cap_thread_read_lines(
    mut lines: Vec<goat2_contracts::LogLine>,
    max_bytes: usize,
) -> (Vec<goat2_contracts::LogLine>, bool) {
    if lines.len() <= 1 {
        return (lines, false);
    }
    let mut total_bytes = 0usize;
    let mut keep_count = 0usize;
    for line in lines.iter().rev() {
        let size = serde_json::to_vec(line).map(|v| v.len()).unwrap_or(0) + 1;
        if keep_count > 0 && total_bytes.saturating_add(size) > max_bytes {
            break;
        }
        total_bytes = total_bytes.saturating_add(size);
        keep_count += 1;
    }
    if keep_count >= lines.len() {
        return (lines, false);
    }
    let drop_count = lines.len() - keep_count;
    lines.drain(..drop_count);
    (lines, true)
}

#[cfg(test)]
mod paging_tests {
    use super::*;
    use goat2_contracts::{
        ChildCounts, EngineConfig, Epoch, FollowUpMode, LogLine, ModelSelection,
        ProviderInstanceId, RuntimeMode, ThreadKind, ThreadStatus,
    };

    fn card(id: &str, updated_at: &str) -> ThreadCard {
        ThreadCard {
            has_delivered_conversation: None,
            goal: None,
            interaction_mode: Default::default(),
            id: ThreadId::from(id),
            kind: ThreadKind::Worker,
            title: format!("worker {id}"),
            project_id: None,
            bot_id: None,
            parent: None,
            launched_by: None,
            side_chat_of: None,
            engine: EngineConfig {
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::from("codex"),
                model_selection: ModelSelection {
                    instance_id: ProviderInstanceId::from("codex"),
                    model: "m".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::Auto,
                cwd: "/tmp".into(),
            },
            engine_ref: None,
            status: ThreadStatus::Idle,
            needs_you: None,
            active_run_id: None,
            effective_cwd: None,
            active_run_started_at: None,
            created_at: None,
            latest_user_message_at: None,
            latest_answer_excerpt: String::new(),
            children: ChildCounts::default(),
            follow_up_mode: FollowUpMode::Steer,
            archived_at: None,
            pinned_at: None,
            pin_order_key: None,
            workspace: None,
            snoozed_until: None,
            snoozed_at: None,
            settled_at: None,
            unsettled_at: None,
            settled_override: None,
            auto_settle_disabled_at: None,
            forked_from: None,
            title_source: None,
            needs_you_at: None,
            last_activity_at: None,
            latest_run_completed_at: None,
            latest_run_outcome: None,
            latest_run_reason: None,
            last_snooze_wake_at: None,
            updated_at: updated_at.into(),
            epoch: Epoch::new("ep-1"),
            applied_seq: 1,
            card_seq: 1,
            open_asks: 0,
            unread: false,
            woke_at: None,
            context_usage: None,
            open_resends: None,
            pull_requests: None,
            background_wake: false,
            can_promote_to_steer: None,
            title_regeneration: None,
            last_title_regeneration: None,
            machine: None,
            fenced: None,
            provider_wait: None,
            start_hold: None,
            run_stop: None,
            repository_key: None,
            checkout: None,
            handoff_pending: None,
            bot_work_kind: None,
        }
    }

    #[test]
    fn thread_list_pagination_is_deterministic_with_timestamp_ties_and_exhausts_cleanly() {
        let cards = vec![
            card("thr-c", "2026-12-01T10:00:00Z"),
            card("thr-a", "2026-12-01T12:00:00Z"),
            card("thr-b", "2026-12-01T12:00:00Z"),
            card("thr-d", "2026-12-01T11:00:00Z"),
            card("thr-e", "2026-12-01T09:00:00Z"),
        ];
        let mut seen = Vec::new();
        let mut cursor: Option<ThreadListCursor> = None;
        let mut pages = 0usize;
        loop {
            pages += 1;
            let (page, truncated, next_cursor) =
                paginate_thread_cards(cards.clone(), 2, cursor.as_ref());
            seen.extend(page.into_iter().map(|c| c.id.as_str().to_owned()));
            if !truncated {
                assert!(next_cursor.is_none());
                break;
            }
            let raw = next_cursor.expect("truncated page must return nextCursor");
            cursor = Some(serde_json::from_str(&raw).unwrap());
        }
        assert_eq!(pages, 3);
        assert_eq!(seen, vec!["thr-a", "thr-b", "thr-d", "thr-c", "thr-e"]);
    }

    #[test]
    fn thread_read_page_byte_cap_trims_front_preserving_seamless_before_paging() {
        let make_line = |seq: u64, payload_len: usize| LogLine {
            v: 1,
            seq,
            at: "2026-12-01T12:00:00Z".into(),
            event: LogEvent::UserNotified(UserNotified {
                stall: None,
                run_id: None,
                kind: goat2_contracts::NotifyKind::Ack,
                text: "x".repeat(payload_len),
                source: None,
            }),
        };
        let all: Vec<LogLine> = (1..=6).map(|seq| make_line(seq, 8000)).collect();
        // Walk backwards with `before`, just like thread.read callers do.
        let mut collected_seqs = Vec::new();
        let mut before = u64::MAX;
        loop {
            let window: Vec<LogLine> = all.iter().filter(|l| l.seq < before).cloned().collect();
            if window.is_empty() {
                break;
            }
            let (kept, trimmed) = cap_thread_read_lines(window, THREAD_READ_PAGE_MAX_BYTES);
            assert!(!kept.is_empty());
            for l in kept.iter().rev() {
                collected_seqs.push(l.seq);
            }
            if !trimmed {
                break;
            }
            before = kept.first().unwrap().seq;
        }
        collected_seqs.reverse();
        assert_eq!(collected_seqs, vec![1, 2, 3, 4, 5, 6]);

        // Even a single line exceeding the budget is still returned so paging advances.
        let huge = vec![make_line(1, 40_000), make_line(2, 40_000)];
        let (kept, trimmed) = cap_thread_read_lines(huge, THREAD_READ_PAGE_MAX_BYTES);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].seq, 2);
        assert!(trimmed);
    }
}

#[cfg(test)]
mod mcp3b_contract_tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use goat2_contracts::{
        DecisionOption, EngineConfig, ItemId, LogEvent, ModelSelection, NotifyKind, ParentRef,
        ProjectId, RequestKind, RunId, RuntimeMode, ThreadId, ThreadKind, UserNotified,
    };
    use serde_json::json;

    use crate::api::{
        Caller, DecisionRequestArgs, ErrorCode, McpHost, ReportOutcome, ReportResultArgs,
        SurfaceResult, TaskCancelArgs, TaskReadArgs, ThreadLaunchArgs, ThreadListArgs,
        ThreadReadArgs, ThreadSearchArgs, ThreadSendArgs, ThreadUnwatchArgs, ThreadWaitArgs,
    };
    use crate::core::commands::{NewThread, create_thread};
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::{LaneAStore, ThreadStore};

    fn make_host() -> (tempfile::TempDir, Host, ThreadId, Caller) {
        make_host_with_faults(goat2_thread_store::Faults::default())
    }

    fn register_bot_fixture(host: &Host, thread: &ThreadId) {
        let bot: goat2_contracts::BotProfile = serde_json::from_value(json!({
            "botId":"bot-test", "name":"Test bot", "purpose":"test",
            "face":{"shape":"circle","color":"blue","goat":false},
            "role":"member", "sessionThreadId":thread,
            "defaultModelSelection":{"instanceId":"codex","model":"gpt-5"}
        }))
        .unwrap();
        host.inner.bots.lock().unwrap().push(bot);
    }

    #[tokio::test]
    async fn host_completion_wake_is_not_fenced_by_the_wait_call_deadline() {
        use goat2_host_ports::brain_deadline::{BrainDeadline, CALL_BRAIN_DEADLINE};
        let (_dir, host, parent, _caller) = make_host();
        let target = ThreadId::new("completion-target");
        let deadline = BrainDeadline {
            until: std::time::Instant::now() - std::time::Duration::from_secs(1),
            until_wall_ms: 0,
        };
        CALL_BRAIN_DEADLINE
            .scope(
                deadline,
                host.wake_wait_completion(&parent, &target, json!({"outcome":"replied"})),
            )
            .await;
        let lines = host.inner.store.read_after(&parent, 0).unwrap();
        assert_eq!(lines.iter().filter(|line| matches!(&line.event, LogEvent::InputAccepted(input) if matches!(input.from, goat2_contracts::InputSource::System) && input.text.contains(target.as_str()))).count(), 1);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn promoted_child_result_wakes_once_before_wait_is_polled() {
        let (dir, host, parent, caller) = make_host();
        let child = make_child(&host, &dir, &parent, "early-result", None);
        host.runtime_update(&child, |rt| rt.busy = true);
        let (mut live, _) = host.watch(&parent);
        let mut wait = Box::pin(host.wait_child(&caller, &child, Some(10_000)));
        assert!(futures_util::poll!(&mut wait).is_pending());
        let foreign = host.add_waiter_with_detached(
            &child,
            &ThreadId::new("foreign-thread"),
            RunId::new("foreign-run"),
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
            true,
        );
        assert_eq!(
            host.promote_inflight_waits(
                &parent,
                &caller.run_id,
                goat2_contracts::InputId::new("followup")
            ),
            1
        );
        let outcome = super::super::ChildOutcome {
            child_thread_id: child.clone(),
            child_run_id: Some(RunId::new("child-run")),
            status: goat2_contracts::ChildResultStatus::Completed,
            summary: "done".into(),
            cursor: goat2_contracts::ThreadCursor {
                epoch: goat2_contracts::Epoch::new("e"),
                seq: 1,
            },
        };
        assert!(host.send(
            &parent,
            crate::core::actor::Msg::ChildResult {
                outcome,
                delivered_in_wait: false
            }
        ));
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if let Ok(crate::api::ThreadLive::Line(line)) = live.recv().await
                    && let LogEvent::InputAccepted(input) = &line.event
                    && matches!(&input.from, goat2_contracts::InputSource::Child { thread_id } if thread_id == &child) { break; }
            }
        }).await.expect("child result woke caller");
        assert!(
            foreign.await.is_ok(),
            "independent waiter received the result"
        );
        crate::core::commands::ask(&host, &parent, |tx| {
            crate::core::actor::Msg::CancelWatchWakes(Vec::new(), tx)
        })
        .await
        .unwrap();
        let lines = host.inner.store.read_after(&parent, 0).unwrap();
        assert_eq!(lines.iter().filter(|line| matches!(&line.event, LogEvent::ChildReported(report) if report.child_thread_id == child)).count(), 1);
        assert_eq!(lines.iter().filter(|line| matches!(&line.event, LogEvent::InputAccepted(input) if matches!(&input.from, goat2_contracts::InputSource::Child { thread_id } if thread_id == &child))).count(), 1);
        let SurfaceResult::Ok { value, .. } = wait.await else {
            panic!("wait failed")
        };
        assert_eq!(value["released"], "promoted_to_background");
        host.shutdown().await;
    }

    async fn promoted_foreign_wait_wakes(reply: bool, completes: bool) {
        use std::time::Duration;
        let (dir, host, parent, caller) = make_host();
        let target = make_top_level(&host, &dir, "watched", None);
        let run = RunId::new("watched-run");
        host.append(
            &target,
            vec![LogEvent::RunStarted(goat2_contracts::RunStarted {
                run_id: run.clone(),
                input_ids: Vec::new(),
                generation: 1,
                engine_ref: None,
            })],
        )
        .unwrap();
        host.runtime_update(&target, |rt| rt.busy = true);
        let args = ThreadWaitArgs {
            thread_id: target.clone(),
            timeout_ms: Some(if completes { 10_000 } else { 50 }),
            host: None,
            run_id: None,
            until_delegated_work_settled: None,
            after_seq: reply.then_some(0),
            input_id: None,
            return_reply: reply.then_some(true),
        };
        let (mut live, _) = host.watch(&parent);
        let mut wait = Box::pin(host.thread_wait(&caller, args));
        assert!(futures_util::poll!(&mut wait).is_pending());
        assert_eq!(
            host.promote_inflight_waits(
                &parent,
                &caller.run_id,
                goat2_contracts::InputId::new("followup")
            ),
            1
        );
        let SurfaceResult::Ok { value, .. } = wait.await else {
            panic!("wait failed")
        };
        assert_eq!(value["released"], "promoted_to_background");
        assert_eq!(value["wakesOnCompletion"], true);
        assert!(value["backgroundDeadlineMs"].as_u64().is_some());
        if completes {
            host.append(
                &target,
                vec![LogEvent::RunFinished(goat2_contracts::RunFinished {
                    run_id: run,
                    outcome: goat2_contracts::RunOutcome::Completed,
                    reason: None,
                    stopped_by: None,
                    token_usage: None,
                    model_unavailable: None,
                })],
            )
            .unwrap();
        }
        let wake = tokio::time::timeout(
            Duration::from_millis(if completes { 2_000 } else { 300 }),
            async {
                loop {
                    if let Ok(crate::api::ThreadLive::Line(line)) = live.recv().await
                        && let LogEvent::InputAccepted(input) = &line.event
                        && matches!(input.from, goat2_contracts::InputSource::System)
                        && input.text.contains(target.as_str())
                    {
                        break input.clone();
                    }
                }
            },
        )
        .await;
        if completes {
            let input = wake.expect("background completion woke caller");
            assert!(input.text.contains("watched-run"));
            crate::core::commands::ask(&host, &parent, |tx| {
                crate::core::actor::Msg::CancelWatchWakes(Vec::new(), tx)
            })
            .await
            .unwrap();
            let count = host.inner.store.read_after(&parent, 0).unwrap().iter().filter(|line| matches!(&line.event, LogEvent::InputAccepted(input) if matches!(input.from, goat2_contracts::InputSource::System) && input.text.contains(target.as_str()))).count();
            assert_eq!(count, 1);
        } else {
            assert!(wake.is_err(), "timeout must not wake caller");
        }
        host.shutdown().await;
    }

    #[tokio::test]
    async fn promoted_foreign_run_end_wakes_on_completion() {
        promoted_foreign_wait_wakes(false, true).await;
    }

    #[tokio::test]
    async fn promoted_foreign_reply_wakes_on_completion() {
        promoted_foreign_wait_wakes(true, true).await;
    }

    #[tokio::test]
    async fn promoted_foreign_wait_timeout_does_not_wake() {
        promoted_foreign_wait_wakes(false, false).await;
    }

    #[tokio::test]
    async fn host_shutdown_aborts_promoted_background_watch() {
        let (dir, host, parent, caller) = make_host();
        let target = make_top_level(&host, &dir, "shutdown-watch", None);
        let run = RunId::new("shutdown-watch-run");
        host.append(
            &target,
            vec![LogEvent::RunStarted(goat2_contracts::RunStarted {
                run_id: run.clone(),
                input_ids: Vec::new(),
                generation: 1,
                engine_ref: None,
            })],
        )
        .unwrap();
        host.runtime_update(&target, |rt| rt.busy = true);
        let (mut live, _) = host.watch(&parent);
        let mut wait = Box::pin(host.wait_run_end(&caller, &target, None, Some(10_000)));
        assert!(futures_util::poll!(&mut wait).is_pending());
        assert_eq!(
            host.promote_inflight_waits(
                &parent,
                &caller.run_id,
                goat2_contracts::InputId::new("followup")
            ),
            1
        );
        let SurfaceResult::Ok { value, .. } = wait.await else {
            panic!("wait failed")
        };
        assert_eq!(value["wakesOnCompletion"], true);
        let weak = Arc::downgrade(&host.inner);
        host.shutdown().await;
        host.append(
            &target,
            vec![LogEvent::RunFinished(goat2_contracts::RunFinished {
                run_id: run,
                outcome: goat2_contracts::RunOutcome::Completed,
                reason: None,
                stopped_by: None,
                token_usage: None,
                model_unavailable: None,
            })],
        )
        .unwrap();
        let wake = tokio::time::timeout(std::time::Duration::from_millis(300), async {
            loop {
                if let Ok(crate::api::ThreadLive::Line(line)) = live.recv().await
                    && let LogEvent::InputAccepted(input) = &line.event
                    && input.text.contains(target.as_str())
                {
                    break;
                }
            }
        })
        .await;
        assert!(wake.is_err(), "shutdown must prevent a background wake");
        drop(host);
        assert!(
            weak.upgrade().is_none(),
            "background watch retained the host after shutdown"
        );
    }

    #[tokio::test]
    async fn promoted_nonchild_outcome_wait_wakes_on_completion() {
        let (dir, host, parent, caller) = make_host();
        let target = make_top_level(&host, &dir, "launched", None);
        host.runtime_update(&target, |rt| rt.busy = true);
        let (mut live, _) = host.watch(&parent);
        let mut wait = Box::pin(host.wait_child(&caller, &target, Some(10_000)));
        assert!(futures_util::poll!(&mut wait).is_pending());
        assert_eq!(
            host.promote_inflight_waits(
                &parent,
                &caller.run_id,
                goat2_contracts::InputId::new("followup")
            ),
            1
        );
        let SurfaceResult::Ok { value, .. } = wait.await else {
            panic!("wait failed")
        };
        assert_eq!(value["wakesOnCompletion"], true);
        assert_eq!(value["threadId"], target.as_str());
        let outcome = super::super::ChildOutcome {
            child_thread_id: target.clone(),
            child_run_id: Some(RunId::new("launched-run")),
            status: goat2_contracts::ChildResultStatus::Completed,
            summary: "done".into(),
            cursor: goat2_contracts::ThreadCursor {
                epoch: goat2_contracts::Epoch::new("e"),
                seq: 1,
            },
        };
        assert!(host.deliver_to_waiters(&outcome));
        let input = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if let Ok(crate::api::ThreadLive::Line(line)) = live.recv().await
                    && let LogEvent::InputAccepted(input) = &line.event
                    && matches!(input.from, goat2_contracts::InputSource::System)
                    && input.text.contains(target.as_str())
                {
                    break input.clone();
                }
            }
        })
        .await
        .expect("launched result woke caller");
        assert!(input.text.contains("launched-run"));
        crate::core::commands::ask(&host, &parent, |tx| {
            crate::core::actor::Msg::CancelWatchWakes(Vec::new(), tx)
        })
        .await
        .unwrap();
        let count = host.inner.store.read_after(&parent, 0).unwrap().iter().filter(|line| matches!(&line.event, LogEvent::InputAccepted(input) if matches!(input.from, goat2_contracts::InputSource::System) && input.text.contains(target.as_str()))).count();
        assert_eq!(count, 1);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn promotion_closes_outcome_receiver_before_late_delivery() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let (dir, host, parent, caller) = make_host();
        let child = make_child(&host, &dir, &parent, "race", None);
        host.runtime_update(&child, |rt| rt.busy = true);
        let mut wait = Box::pin(host.wait_child(&caller, &child, Some(10_000)));
        assert!(futures_util::poll!(&mut wait).is_pending());
        let sender = host
            .inner
            .waiters
            .lock()
            .unwrap()
            .remove(&child)
            .unwrap()
            .pop()
            .unwrap()
            .tx;
        let outcome = super::super::ChildOutcome {
            child_thread_id: child.clone(),
            child_run_id: None,
            status: goat2_contracts::ChildResultStatus::Completed,
            summary: "done".into(),
            cursor: goat2_contracts::ThreadCursor {
                epoch: goat2_contracts::Epoch::new("e"),
                seq: 1,
            },
        };
        let rejected = Arc::new(AtomicBool::new(false));
        let observed = rejected.clone();
        *super::PROMOTION_RACE_HOOK.lock().unwrap() = Some((
            child.clone(),
            Box::new(move || {
                observed.store(sender.send(outcome).is_err(), Ordering::SeqCst);
            }),
        ));
        assert_eq!(
            host.promote_inflight_waits(
                &parent,
                &caller.run_id,
                goat2_contracts::InputId::new("followup")
            ),
            1
        );
        let SurfaceResult::Ok { value, .. } = wait.await else {
            panic!("wait failed")
        };
        assert_eq!(value["released"], "promoted_to_background");
        assert!(
            rejected.load(Ordering::SeqCst),
            "late outcome must be returned to its sender for fallback delivery"
        );
        // The start/continue wait owns a separately registered outcome receiver.
        let (dir, host, parent, caller) = make_host();
        let child = make_child(&host, &dir, &parent, "start-race", None);
        host.runtime_update(&child, |rt| rt.busy = true);
        let (guard, promotion) = host.register_inflight_wait(
            &parent,
            &caller.run_id,
            super::super::wait_promotion::InflightWaitKind::StartWait,
            Some(&child),
        );
        let rx = host.add_waiter_with_detached(
            &child,
            &caller.thread_id,
            caller.run_id.clone(),
            guard.detached_flag(),
            false,
        );
        let mut wait = Box::pin(host.wait_started_child(
            &caller,
            &child,
            std::time::Duration::from_secs(10),
            rx,
            promotion,
        ));
        assert!(futures_util::poll!(&mut wait).is_pending());
        let sender = host
            .inner
            .waiters
            .lock()
            .unwrap()
            .remove(&child)
            .unwrap()
            .pop()
            .unwrap()
            .tx;
        let outcome = super::super::ChildOutcome {
            child_thread_id: child.clone(),
            child_run_id: None,
            status: goat2_contracts::ChildResultStatus::Completed,
            summary: "done".into(),
            cursor: goat2_contracts::ThreadCursor {
                epoch: goat2_contracts::Epoch::new("e"),
                seq: 1,
            },
        };
        let rejected = Arc::new(AtomicBool::new(false));
        let observed = rejected.clone();
        *super::PROMOTION_RACE_HOOK.lock().unwrap() = Some((
            child.clone(),
            Box::new(move || {
                observed.store(sender.send(outcome).is_err(), Ordering::SeqCst);
            }),
        ));
        assert_eq!(
            host.promote_inflight_waits(
                &parent,
                &caller.run_id,
                goat2_contracts::InputId::new("followup")
            ),
            1
        );
        let SurfaceResult::Ok { value, .. } = wait.await else {
            panic!("wait failed")
        };
        assert_eq!(value["released"], "promoted_to_background");
        assert!(rejected.load(Ordering::SeqCst));
        drop(guard);
    }

    #[tokio::test]
    async fn wait_run_end_and_reply_wait_promote_on_human_message_but_ignore_system_or_child_input()
    {
        use crate::core::actor::{Msg, NewInput};
        use crate::core::commands::ask;
        use goat2_contracts::{InputMode, InputSource};
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
        let fake = Arc::new(FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        }));
        let host = Host::open(
            HostOptions::new(
                dir.path().to_path_buf(),
                1,
                "test".into(),
                dir.path().display().to_string(),
            ),
            store,
            fake.clone(),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let bot = host.bots_snapshot()[0].session_thread_id.clone();
        let input = |key: &str, from, mode| NewInput {
            caller_run: None,
            from,
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            text: key.into(),
            attachments: Vec::new(),
            context_records: Vec::new(),
            mode: Some(mode),
            client_request_id: key.into(),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            model_override: None,
        };
        ask(&host, &bot, |tx| {
            Msg::Input(input("start", InputSource::User, InputMode::Followup), tx)
        })
        .await
        .unwrap();
        let caller = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(rt) = host.runtime_of(&bot)
                    && let Some(run_id) = rt.active_run
                {
                    break Caller {
                        thread_id: bot.clone(),
                        run_id,
                        process_generation: rt.process_generation,
                        kind: ThreadKind::Bot,
                    };
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("bot started");
        let target = make_top_level(&host, &dir, "watched", None);
        host.runtime_update(&target, |rt| rt.busy = true);
        let args = ThreadWaitArgs {
            thread_id: target.clone(),
            timeout_ms: Some(10_000),
            host: None,
            run_id: None,
            until_delegated_work_settled: None,
            after_seq: Some(0),
            input_id: None,
            return_reply: Some(true),
        };
        let mut reply = Box::pin(host.thread_wait_reply(&caller, args));
        let mut run = Box::pin(host.wait_run_end(&caller, &target, None, Some(10_000)));
        assert!(futures_util::poll!(&mut reply).is_pending());
        assert!(futures_util::poll!(&mut run).is_pending());
        ask(&host, &bot, |tx| {
            Msg::Input(
                input("system", InputSource::System, InputMode::Followup),
                tx,
            )
        })
        .await
        .unwrap();
        assert!(futures_util::poll!(&mut reply).is_pending());
        assert!(futures_util::poll!(&mut run).is_pending());
        ask(&host, &bot, |tx| {
            Msg::Input(
                input(
                    "child",
                    InputSource::Child {
                        thread_id: target.clone(),
                    },
                    InputMode::Followup,
                ),
                tx,
            )
        })
        .await
        .unwrap();
        assert!(futures_util::poll!(&mut reply).is_pending());
        assert!(futures_util::poll!(&mut run).is_pending());
        let mut agent = input("agent", InputSource::User, InputMode::Followup);
        agent.created_by = Some(goat2_contracts::Actor::Agent);
        ask(&host, &bot, |tx| Msg::Input(agent, tx)).await.unwrap();
        assert!(futures_util::poll!(&mut reply).is_pending());
        assert!(futures_util::poll!(&mut run).is_pending());
        let ack = ask(&host, &bot, |tx| {
            Msg::Input(
                input("followup", InputSource::User, InputMode::Followup),
                tx,
            )
        })
        .await
        .unwrap();
        let SurfaceResult::Ok { value, .. } =
            tokio::time::timeout(Duration::from_secs(1), &mut run)
                .await
                .unwrap()
        else {
            panic!("run wait failed")
        };
        assert_eq!(value["triggerInputId"], ack.input_id.as_str());
        let SurfaceResult::Ok { value, .. } =
            tokio::time::timeout(Duration::from_secs(1), &mut reply)
                .await
                .expect("reply promoted")
        else {
            panic!("reply wait failed")
        };
        assert_eq!(value["released"], "promoted_to_background");
        assert_eq!(value["triggerInputId"], ack.input_id.as_str());
        let args = ThreadWaitArgs {
            thread_id: target.clone(),
            timeout_ms: Some(10_000),
            host: None,
            run_id: None,
            until_delegated_work_settled: None,
            after_seq: Some(0),
            input_id: None,
            return_reply: Some(true),
        };
        let mut reply = Box::pin(host.thread_wait_reply(&caller, args));
        let mut run = Box::pin(host.wait_run_end(&caller, &target, None, Some(10_000)));
        assert!(futures_util::poll!(&mut reply).is_pending());
        assert!(futures_util::poll!(&mut run).is_pending());
        let ack = ask(&host, &bot, |tx| {
            Msg::Input(input("steer", InputSource::User, InputMode::Steer), tx)
        })
        .await
        .unwrap();
        for result in [
            tokio::time::timeout(Duration::from_secs(1), &mut run)
                .await
                .unwrap(),
            tokio::time::timeout(Duration::from_secs(1), &mut reply)
                .await
                .unwrap(),
        ] {
            let SurfaceResult::Ok { value, .. } = result else {
                panic!("wait failed")
            };
            assert_eq!(value["released"], "promoted_to_background");
            assert_eq!(value["triggerInputId"], ack.input_id.as_str());
        }
        let args: crate::api::ThreadStartMcpInput =
            serde_json::from_value(json!({"task":"child task", "mode":"wait"})).unwrap();
        let mut start = Box::pin(host.thread_start(&caller, args));
        let child = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                assert!(
                    futures_util::poll!(&mut start).is_pending(),
                    "start returned before promotion"
                );
                if let Some(child) = host.wait_mode_children(&caller.run_id).first() {
                    break child.clone();
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("child wait registered");
        ask(&host, &bot, |tx| {
            Msg::Input(
                input("start-followup", InputSource::User, InputMode::Followup),
                tx,
            )
        })
        .await
        .unwrap();
        let SurfaceResult::Ok { value, .. } =
            tokio::time::timeout(Duration::from_secs(1), &mut start)
                .await
                .expect("start wait promoted")
        else {
            panic!("start wait failed")
        };
        assert_eq!(value["released"], "promoted_to_background");
        assert_eq!(value["childThreadId"], child.as_str());
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.active_turn(&child).is_none() || fake.active_turn(&bot).is_none() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("child turn started");
        assert!(fake.finish_turn(&child, "review done"));
        tokio::time::timeout(Duration::from_secs(10), async {
            while host.runtime_of(&child).is_some_and(|rt| rt.busy) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("child completed");
        let args: crate::api::ThreadStartMcpInput = serde_json::from_value(
            json!({"task":"review again", "role":"review", "mode":"wait", "continueFrom":child}),
        )
        .unwrap();
        let mut continued = Box::pin(host.thread_start(&caller, args));
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                assert!(
                    futures_util::poll!(&mut continued).is_pending(),
                    "continuation returned early"
                );
                if host.waiting_on(&child) {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("continuation wait registered");
        ask(&host, &bot, |tx| {
            Msg::Input(
                input("continue-followup", InputSource::User, InputMode::Followup),
                tx,
            )
        })
        .await
        .unwrap();
        let SurfaceResult::Ok { value, .. } =
            tokio::time::timeout(Duration::from_secs(1), &mut continued)
                .await
                .expect("continuation promoted")
        else {
            panic!("continuation failed")
        };
        assert_eq!(value["released"], "promoted_to_background");
        assert_eq!(value["childThreadId"], child.as_str());
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.active_turn(&child).is_none() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("continued child started");
        host.record_wait_mode(&caller.run_id, &child);
        let mut child_wait = Box::pin(host.wait_child(&caller, &child, Some(10_000)));
        assert!(futures_util::poll!(&mut child_wait).is_pending());
        let control = make_child(&host, &dir, &bot, "control", None);
        ask(&host, &control, |tx| {
            Msg::Input(
                input("control", InputSource::System, InputMode::Followup),
                tx,
            )
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.active_turn(&control).is_none() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("control child started");
        host.record_wait_mode(&caller.run_id, &control);
        let reply_child = make_child(&host, &dir, &bot, "reply-child", None);
        ask(&host, &reply_child, |tx| {
            Msg::Input(
                input(
                    "reply-child-start",
                    InputSource::System,
                    InputMode::Followup,
                ),
                tx,
            )
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.active_turn(&reply_child).is_none() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("reply child started");
        host.record_wait_mode(&caller.run_id, &reply_child);
        let reply_args = ThreadWaitArgs {
            thread_id: reply_child.clone(),
            timeout_ms: Some(10_000),
            host: None,
            run_id: None,
            until_delegated_work_settled: None,
            after_seq: Some(0),
            input_id: None,
            return_reply: Some(true),
        };
        let mut reply_child_wait = Box::pin(host.thread_wait_reply(&caller, reply_args));
        assert!(futures_util::poll!(&mut reply_child_wait).is_pending());
        ask(&host, &bot, |tx| {
            Msg::Input(
                input(
                    "child-followup-again",
                    InputSource::User,
                    InputMode::Followup,
                ),
                tx,
            )
        })
        .await
        .unwrap();
        // Do not poll child_wait: the actor must detach before processing the next input.
        let mut interrupt_wait = Box::pin(host.wait_run_end(&caller, &target, None, Some(10_000)));
        assert!(futures_util::poll!(&mut interrupt_wait).is_pending());
        ask(&host, &bot, |tx| {
            Msg::Input(
                input("interrupt", InputSource::User, InputMode::Interrupt),
                tx,
            )
        })
        .await
        .unwrap();
        assert!(futures_util::poll!(&mut interrupt_wait).is_pending());
        drop(interrupt_wait);
        tokio::time::timeout(Duration::from_secs(10), async {
            while !fake.calls().iter().any(|call| matches!(call, crate::engine::fake::FakeCall::Interrupt { thread_id, .. } if thread_id == &control)) {
                tokio::task::yield_now().await;
            }
        }).await.expect("control child interrupted");
        ask(&host, &child, |tx| Msg::CancelWatchWakes(Vec::new(), tx))
            .await
            .unwrap();
        assert!(!fake.calls().iter().any(|call| matches!(call, crate::engine::fake::FakeCall::Interrupt { thread_id, .. } if thread_id == &child)));
        assert!(host.runtime_of(&child).is_some_and(|rt| rt.busy));
        ask(&host, &reply_child, |tx| {
            Msg::CancelWatchWakes(Vec::new(), tx)
        })
        .await
        .unwrap();
        assert!(!fake.calls().iter().any(|call| matches!(call, crate::engine::fake::FakeCall::Interrupt { thread_id, .. } if thread_id == &reply_child)), "reply-wait child must not be interrupted");
        assert!(host.runtime_of(&reply_child).is_some_and(|rt| rt.busy));
        let SurfaceResult::Ok { value, .. } =
            tokio::time::timeout(Duration::from_secs(1), &mut reply_child_wait)
                .await
                .expect("reply wait promoted")
        else {
            panic!("reply wait failed")
        };
        assert_eq!(value["released"], "promoted_to_background");
        let SurfaceResult::Ok { value, .. } =
            tokio::time::timeout(Duration::from_secs(1), &mut child_wait)
                .await
                .expect("child wait promoted")
        else {
            panic!("child wait failed")
        };
        assert_eq!(value["released"], "promoted_to_background");

        let worker = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(rt) = host.runtime_of(&child)
                    && let Some(run_id) = rt.active_run
                {
                    break Caller {
                        thread_id: child.clone(),
                        run_id,
                        process_generation: rt.process_generation,
                        kind: ThreadKind::Worker,
                    };
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("worker started");
        let mut worker_wait = Box::pin(host.wait_run_end(&worker, &target, None, Some(10_000)));
        assert!(futures_util::poll!(&mut worker_wait).is_pending());
        ask(&host, &child, |tx| {
            Msg::Input(
                input("worker-followup", InputSource::User, InputMode::Followup),
                tx,
            )
        })
        .await
        .unwrap();
        assert!(futures_util::poll!(&mut worker_wait).is_pending());
        drop(worker_wait);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn promoted_wait_child_survives_parent_run_finish() {
        use crate::core::actor::{Msg, NewInput};
        use crate::core::commands::ask;
        use goat2_contracts::{InputMode, InputSource};
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
        let fake = Arc::new(FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        }));
        let host = Host::open(
            HostOptions::new(
                dir.path().to_path_buf(),
                1,
                "test".into(),
                dir.path().display().to_string(),
            ),
            store,
            fake.clone(),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let bot = host.bots_snapshot()[0].session_thread_id.clone();
        let input = |key: &str, from| NewInput {
            caller_run: None,
            from,
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            text: key.into(),
            attachments: Vec::new(),
            context_records: Vec::new(),
            mode: Some(InputMode::Followup),
            client_request_id: key.into(),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            model_override: None,
        };
        ask(&host, &bot, |tx| {
            Msg::Input(input("start", InputSource::User), tx)
        })
        .await
        .unwrap();
        let caller = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(rt) = host.runtime_of(&bot)
                    && let Some(run_id) = rt.active_run
                    && fake.active_turn(&bot).is_some()
                {
                    break Caller {
                        thread_id: bot.clone(),
                        run_id,
                        process_generation: rt.process_generation,
                        kind: ThreadKind::Bot,
                    };
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("parent started");
        let child = make_child(&host, &dir, &bot, "child", None);
        ask(&host, &child, |tx| {
            Msg::Input(input("child-start", InputSource::System), tx)
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.active_turn(&child).is_none() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("child started");
        host.record_wait_mode(&caller.run_id, &child);
        let mut wait = Box::pin(host.wait_child(&caller, &child, Some(10_000)));
        assert!(futures_util::poll!(&mut wait).is_pending());
        ask(&host, &bot, |tx| {
            Msg::Input(input("followup", InputSource::User), tx)
        })
        .await
        .unwrap();
        let SurfaceResult::Ok { value, .. } =
            tokio::time::timeout(Duration::from_secs(1), &mut wait)
                .await
                .expect("wait promoted")
        else {
            panic!("wait failed")
        };
        assert_eq!(value["released"], "promoted_to_background");
        assert!(fake.finish_turn(&bot, "done"));
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if host.inner.store.read_after(&bot, 0).unwrap().iter().any(|line| matches!(&line.event, LogEvent::RunFinished(finished) if finished.run_id == caller.run_id)) { break; }
                tokio::task::yield_now().await;
            }
        }).await.expect("parent finished");
        ask(&host, &bot, |tx| Msg::CancelWatchWakes(Vec::new(), tx))
            .await
            .unwrap();
        ask(&host, &child, |tx| Msg::CancelWatchWakes(Vec::new(), tx))
            .await
            .unwrap();
        assert!(!fake.calls().iter().any(|call| matches!(call, crate::engine::fake::FakeCall::Interrupt { thread_id, .. } if thread_id == &child)));
        assert!(host.runtime_of(&child).is_some_and(|rt| rt.busy));
        host.shutdown().await;
    }

    #[tokio::test]
    async fn wait_run_end_promotes_a_non_child_wait() {
        let (dir, host, parent, caller) = make_host();
        let target = make_top_level(&host, &dir, "watched", None);
        host.runtime_update(&target, |rt| rt.busy = true);
        let mut wait = Box::pin(host.wait_run_end(&caller, &target, None, Some(10_000)));
        assert!(futures_util::poll!(&mut wait).is_pending());
        assert_eq!(
            host.promote_inflight_waits(
                &parent,
                &caller.run_id,
                goat2_contracts::InputId::new("followup")
            ),
            1
        );
        let SurfaceResult::Ok { value, .. } = wait.await else {
            panic!("wait failed")
        };
        assert_eq!(value["released"], "promoted_to_background");
        assert_eq!(value["threadId"], target.as_str());
    }

    #[tokio::test]
    async fn delegated_work_settlement_returns_when_child_wait_is_promoted() {
        let (dir, host, parent, caller) = make_host();
        let child = make_child(&host, &dir, &parent, "child", None);
        host.runtime_update(&child, |rt| rt.busy = true);
        let args = ThreadWaitArgs {
            thread_id: child,
            timeout_ms: Some(10_000),
            host: None,
            run_id: None,
            until_delegated_work_settled: Some(true),
            after_seq: None,
            input_id: None,
            return_reply: None,
        };
        let mut wait = Box::pin(host.thread_wait(&caller, args));
        assert!(futures_util::poll!(&mut wait).is_pending());
        assert_eq!(
            host.promote_inflight_waits(
                &parent,
                &caller.run_id,
                goat2_contracts::InputId::new("followup")
            ),
            1
        );
        let SurfaceResult::Ok { value, .. } = wait.await else {
            panic!("wait failed")
        };
        assert_eq!(value["released"], "promoted_to_background");
        assert_eq!(value["delegatedWorkSettled"], false);
    }

    #[tokio::test]
    async fn wait_child_promotes_to_background_on_human_followup_and_delivers_child_reported_later()
    {
        let (dir, host, parent, caller) = make_host();
        let child = make_child(&host, &dir, &parent, "child", None);
        host.runtime_update(&child, |rt| rt.busy = true);
        let waiting = host.clone();
        let c = caller.clone();
        let id = child.clone();
        let task = tokio::spawn(async move { waiting.wait_child(&c, &id, Some(10_000)).await });
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while !host.waiting_on(&child) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let input = goat2_contracts::InputId::new("followup");
        assert_eq!(
            host.promote_inflight_waits(&parent, &RunId::new("other"), input.clone()),
            0
        );
        assert_eq!(
            host.promote_inflight_waits(&parent, &caller.run_id, input),
            1
        );
        let SurfaceResult::Ok { value, .. } = task.await.unwrap() else {
            panic!("wait failed")
        };
        assert_eq!(value["released"], "promoted_to_background");
        assert_eq!(value["triggerInputId"], "followup");
        assert_eq!(
            host.store().card(&child).unwrap().parent.unwrap().thread_id,
            parent
        );
        assert!(!host.waiting_on(&child));
        let outcome = super::super::ChildOutcome {
            child_thread_id: child.clone(),
            child_run_id: None,
            status: goat2_contracts::ChildResultStatus::Completed,
            summary: "done".into(),
            cursor: goat2_contracts::ThreadCursor {
                epoch: goat2_contracts::Epoch::new("e"),
                seq: 1,
            },
        };
        assert!(host.send(
            &parent,
            crate::core::actor::Msg::ChildResult {
                outcome,
                delivered_in_wait: false
            }
        ));
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let lines = host.inner.store.read_after(&parent, 0).unwrap();
                if lines.iter().any(|line| matches!(&line.event, LogEvent::ChildReported(report) if report.child_thread_id == child))
                    && lines.iter().any(|line| matches!(&line.event, LogEvent::InputAccepted(input) if matches!(&input.from, goat2_contracts::InputSource::Child { thread_id } if thread_id == &child))) {
                    break;
                }
                tokio::task::yield_now().await;
            }
        }).await.expect("child report wakes parent");
        host.shutdown().await;
    }

    #[tokio::test]
    async fn wait_child_promotion_does_not_cascade_stop_child_when_parent_run_ends_or_interrupts() {
        let (dir, host, parent, caller) = make_host();
        let child = make_child(&host, &dir, &parent, "child", None);
        host.runtime_update(&child, |rt| rt.busy = true);
        host.record_wait_mode(&caller.run_id, &child);
        let waiting = host.clone();
        let c = caller.clone();
        let id = child.clone();
        let task = tokio::spawn(async move { waiting.wait_child(&c, &id, Some(10_000)).await });
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while !host.waiting_on(&child) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        host.promote_inflight_waits(
            &parent,
            &caller.run_id,
            goat2_contracts::InputId::new("followup"),
        );
        task.await.unwrap();
        assert!(!host.wait_mode_children(&caller.run_id).contains(&child));
        assert!(host.runtime_of(&child).unwrap().busy);
    }

    #[tokio::test]
    async fn wait_child_timeout_prunes_waiter() {
        let (dir, host, parent, caller) = make_host();
        let child = make_child(&host, &dir, &parent, "child", None);
        host.runtime_update(&child, |rt| rt.busy = true);
        let SurfaceResult::Ok { value, .. } = host.wait_child(&caller, &child, Some(1)).await
        else {
            panic!("wait failed")
        };
        assert_eq!(value["released"], "timeout");
        assert!(!host.inner.waiters.lock().unwrap().contains_key(&child));
    }

    #[tokio::test]
    async fn wait_child_promotion_race_preserves_already_delivered_outcome() {
        let (dir, host, parent, caller) = make_host();
        let child = make_child(&host, &dir, &parent, "child", None);
        host.runtime_update(&child, |rt| rt.busy = true);
        let mut wait = Box::pin(host.wait_child(&caller, &child, Some(10_000)));
        assert!(futures_util::poll!(&mut wait).is_pending());
        let outcome = super::super::ChildOutcome {
            child_thread_id: child.clone(),
            child_run_id: None,
            status: goat2_contracts::ChildResultStatus::Completed,
            summary: "done".into(),
            cursor: goat2_contracts::ThreadCursor {
                epoch: goat2_contracts::Epoch::new("e"),
                seq: 1,
            },
        };
        assert!(host.deliver_to_waiters(&outcome));
        host.promote_inflight_waits(
            &parent,
            &caller.run_id,
            goat2_contracts::InputId::new("followup"),
        );
        let SurfaceResult::Ok { value, .. } = wait.await else {
            panic!("wait failed")
        };
        assert_eq!(value["released"], "completed");
    }

    #[tokio::test]
    async fn mcp_plan_probe_does_not_block_stop_or_other_command() {
        use crate::api::WsHost;
        use std::time::Duration;

        for path in ["thread.start", "task.create", "thread.launch"] {
            let dir = tempfile::tempdir().unwrap();
            let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
            let fake = FakeEngine::new(FakeScript {
                auto_finish: false,
                ..FakeScript::default()
            });
            fake.set_supports_plan_mode(true);
            fake.set_probe(Ok(serde_json::from_value(json!({"installed":true,"version":"1","status":"ready","auth":{"status":"authenticated"},"models":[],"checkedAt":"2026-12-02T00:00:00Z"})).unwrap()));
            let mut opts = HostOptions::new(
                dir.path().to_path_buf(),
                1,
                "token".into(),
                dir.path().display().to_string(),
            );
            opts.plan_mode_enabled = true;
            let host = Host::open(
                opts,
                store,
                Arc::new(fake.clone()),
                StallRecorder::open(dir.path()).unwrap(),
            )
            .unwrap();
            host.set_mcp_url("http://127.0.0.1:1/mcp".into());
            host.start(&[]).await.unwrap();
            let card = create_thread(
                &host,
                None,
                NewThread {
                    project_id: None,
                    kind: ThreadKind::User,
                    side_chat_of: None,
                    title: "caller".into(),
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    engine: EngineConfig {
                        interaction_mode: None,
                        provider_instance_id: "codex".into(),
                        model_selection: ModelSelection {
                            instance_id: "codex".into(),
                            model: "m".into(),
                            options: None,
                        },
                        runtime_mode: RuntimeMode::Auto,
                        cwd: dir.path().display().to_string(),
                    },
                    bot_work_kind: None,
                },
            )
            .unwrap();
            let send = json!({"type":"send_input","reqId":"r","clientRequestId":"start","threadId":card.id,"text":"start","mode":"followup"});
            host.command(serde_json::from_value(send).unwrap())
                .await
                .unwrap();
            let run_id = tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    if let Some(run) = host.runtime_of(&card.id).and_then(|rt| rt.active_run) {
                        break run;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("caller run started");
            let generation = host.runtime_of(&card.id).unwrap().process_generation;
            let caller = Caller {
                thread_id: card.id.clone(),
                run_id,
                kind: ThreadKind::User,
                process_generation: generation,
            };
            let hold = fake.hold_probes();
            let h = host.clone();
            let p = path.to_owned();
            let launch = tokio::spawn(async move {
                match p.as_str() {
                    "thread.start" => {
                        h.thread_start(
                            &caller,
                            serde_json::from_value(
                                json!({"task":"child","interactionMode":"plan"}),
                            )
                            .unwrap(),
                        )
                        .await
                    }
                    "task.create" => {
                        h.task_create(
                            &caller,
                            serde_json::from_value(
                                json!({"task":"child","interactionMode":"plan"}),
                            )
                            .unwrap(),
                        )
                        .await
                    }
                    _ => {
                        h.thread_launch(
                            &caller,
                            serde_json::from_value(
                                json!({"title":"child","interactionMode":"plan"}),
                            )
                            .unwrap(),
                        )
                        .await
                    }
                }
            });
            tokio::time::timeout(Duration::from_secs(10), async {
                while fake.probes() == 0 {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("probe started");
            let stop = json!({"type":"stop_thread","reqId":"r","clientRequestId":"stop","threadId":card.id});
            tokio::time::timeout(
                Duration::from_secs(3),
                host.command(serde_json::from_value(stop).unwrap()),
            )
            .await
            .expect("Stop must pass the held probe")
            .unwrap();
            let other = json!({"type":"start_thread","reqId":"r","clientRequestId":"other","kind":"user","modelSelection":{"instanceId":"codex","model":"m"}});
            tokio::time::timeout(
                Duration::from_secs(3),
                host.command(serde_json::from_value(other).unwrap()),
            )
            .await
            .expect("unrelated command must pass the held probe")
            .unwrap();
            tokio::time::timeout(Duration::from_secs(10), async {
                while host
                    .runtime_of(&card.id)
                    .and_then(|rt| rt.active_run)
                    .is_some()
                {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("stopped run ended");
            hold.release();
            let result = tokio::time::timeout(Duration::from_secs(10), launch)
                .await
                .unwrap()
                .unwrap();
            assert!(
                matches!(result, SurfaceResult::Error { .. }),
                "stopped caller must not create a child: {path}: {result:?}"
            );
            host.shutdown().await;
        }
    }

    fn make_host_with_faults(
        faults: goat2_thread_store::Faults,
    ) -> (tempfile::TempDir, Host, ThreadId, Caller) {
        let dir = tempfile::tempdir().unwrap();
        make_host_in_with_faults(dir, faults)
    }

    fn make_host_in(dir: tempfile::TempDir) -> (tempfile::TempDir, Host, ThreadId, Caller) {
        make_host_in_with_faults(dir, goat2_thread_store::Faults::default())
    }

    fn make_host_in_with_faults(
        dir: tempfile::TempDir,
        faults: goat2_thread_store::Faults,
    ) -> (tempfile::TempDir, Host, ThreadId, Caller) {
        make_host_with_plan(dir, faults, false)
    }

    fn make_host_with_plan(
        dir: tempfile::TempDir,
        faults: goat2_thread_store::Faults,
        plan: bool,
    ) -> (tempfile::TempDir, Host, ThreadId, Caller) {
        let store: Arc<dyn ThreadStore> = Arc::new(
            LaneAStore::open_with_options(
                dir.path(),
                goat2_thread_store::StoreOptions {
                    faults,
                    ..Default::default()
                },
            )
            .unwrap()
            .0,
        );
        let mut opts = HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "ui-token".into(),
            dir.path().display().to_string(),
        );
        opts.plan_mode_enabled = plan;
        let fake = Arc::new(FakeEngine::new(FakeScript::default()));
        let stall = StallRecorder::open(dir.path()).unwrap();
        let host = Host::open(opts, store, fake, stall).unwrap();
        let card = create_thread(
            &host,
            None,
            NewThread {
                project_id: Some(ProjectId::new("proj-alpha")),
                kind: ThreadKind::User,
                side_chat_of: None,
                title: "Parent thread".into(),
                bot_id: None,
                parent: None,
                launched_by: None,
                engine: EngineConfig {
                    interaction_mode: None,
                    provider_instance_id: "codex".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "gpt-5.3-codex".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::Auto,
                    cwd: dir.path().display().to_string(),
                },
                bot_work_kind: None,
            },
        )
        .unwrap();
        let run_id = RunId::new("run_parent_1");
        host.runtime_update(&card.id, |rt| {
            rt.kind = Some(ThreadKind::User);
            rt.active_run = Some(run_id.clone());
            rt.session_alive = true;
            rt.process_generation = 1;
        });
        let caller = Caller {
            process_generation: 1,
            thread_id: card.id.clone(),
            run_id,
            kind: ThreadKind::User,
        };
        (dir, host, card.id, caller)
    }

    #[tokio::test]
    async fn thread_turn_diff_reads_checkpoints_and_enforces_access_and_budget() {
        let scratch = std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
            .join(".cache/goat2/scratch/l4/turn-diff");
        std::fs::create_dir_all(&scratch).unwrap();
        let (dir, host, id, caller) = make_host_in(tempfile::tempdir_in(&scratch).unwrap());
        let empty = crate::api::ThreadTurnDiffArgs {
            thread_id: id.clone(),
            from_turn_count: 0,
            to_turn_count: 0,
            ignore_whitespace: None,
        };
        assert!(host.thread_turn_diff(&caller, empty).await.is_ok());
        let git = |args: &[&str]| {
            let out = goat2_host_testkit::git()
                .current_dir(dir.path())
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "test@example.invalid"]);
        git(&["config", "user.name", "Test"]);
        let commit = |turn: u32, content: &str| {
            std::fs::write(dir.path().join("file.txt"), content).unwrap();
            git(&["add", "file.txt"]);
            let message = if turn == 0 {
                "checkpoint".to_owned()
            } else {
                format!("checkpoint\n\nGOAT-Start-Turn: {}", turn - 1)
            };
            git(&["commit", "-q", "-m", &message]);
            let reference = crate::checkpoint::diff::checkpoint_ref(id.as_str(), turn);
            git(&["update-ref", &reference, "HEAD"]);
        };
        commit(0, "before\n");
        commit(1, "after\n");
        commit(
            2,
            &format!("after\n{}", "quote \" and café\n".repeat(30000)),
        );
        let args = |thread: &ThreadId, from: u32, to: u32| crate::api::ThreadTurnDiffArgs {
            thread_id: thread.clone(),
            from_turn_count: from,
            to_turn_count: to,
            ignore_whitespace: None,
        };
        let SurfaceResult::Ok { value, .. } = host.thread_turn_diff(&caller, args(&id, 0, 1)).await
        else {
            panic!("diff failed")
        };
        assert!(value["diff"].as_str().unwrap().contains("-before\n+after"));
        assert_eq!(value["truncated"], false);
        let SurfaceResult::Ok { value, .. } = host.thread_turn_diff(&caller, args(&id, 1, 2)).await
        else {
            panic!("large diff failed")
        };
        assert_eq!(value["truncated"], true);
        assert!(serde_json::to_vec(&value).unwrap().len() <= 256 * 1024);
        assert!(
            host.thread_turn_diff(&caller, args(&id, 2, 1))
                .await
                .is_error()
        );
        assert!(
            host.thread_turn_diff(&caller, args(&id, 0, 3))
                .await
                .is_error()
        );
        let other = make_top_level(&host, &dir, "other", None);
        // Any local thread is readable (docs/lanes/MCP-T3.md section 1, GOAT 1 parity).
        let other_diff = host.thread_turn_diff(&caller, args(&other, 0, 0)).await;
        assert!(
            other_diff
                .error()
                .is_none_or(|e| e.reason != "not_your_child")
        );
        assert!(
            host.thread_turn_diff(&caller, args(&ThreadId::new("remote-only"), 0, 0))
                .await
                .is_error()
        );
        assert!(
            serde_json::from_value::<crate::api::ThreadTurnDiffArgs>(json!({
                "threadId": id, "fromTurnCount": 0, "toTurnCount": 1, "host": "remote"
            }))
            .is_err()
        );
    }

    fn make_child(
        host: &Host,
        dir: &tempfile::TempDir,
        parent_id: &ThreadId,
        title: &str,
        project_id: Option<ProjectId>,
    ) -> ThreadId {
        create_thread(
            host,
            None,
            NewThread {
                project_id,
                kind: ThreadKind::Worker,
                side_chat_of: None,
                title: title.into(),
                bot_id: None,
                parent: Some(ParentRef {
                    thread_id: parent_id.clone(),
                    by_item_id: ItemId::new("item_child"),
                }),
                launched_by: None,
                engine: EngineConfig {
                    interaction_mode: None,
                    provider_instance_id: "codex".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "gpt-5.3-codex".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::Auto,
                    cwd: dir.path().display().to_string(),
                },
                bot_work_kind: None,
            },
        )
        .unwrap()
        .id
    }

    fn make_top_level(
        host: &Host,
        dir: &tempfile::TempDir,
        title: &str,
        project_id: Option<ProjectId>,
    ) -> ThreadId {
        create_thread(
            host,
            None,
            NewThread {
                project_id,
                kind: ThreadKind::User,
                side_chat_of: None,
                title: title.into(),
                bot_id: None,
                parent: None,
                launched_by: None,
                engine: EngineConfig {
                    interaction_mode: None,
                    provider_instance_id: "codex".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "gpt-5.3-codex".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::Auto,
                    cwd: dir.path().display().to_string(),
                },
                bot_work_kind: None,
            },
        )
        .unwrap()
        .id
    }

    #[tokio::test]
    async fn thread_send_accepts_message_alias_and_returns_message_id_and_run_id() {
        let (dir, host, parent_id, caller) = make_host();
        let child_id = make_child(&host, &dir, &parent_id, "Worker A", None);

        let args: ThreadSendArgs = serde_json::from_value(json!({
            "threadId": child_id,
            "message": "Run tests via GOAT 1 alias",
            "clientRequestId": "send-alias-1"
        }))
        .expect("message alias should decode into ThreadSendArgs");
        assert_eq!(args.text, "Run tests via GOAT 1 alias");
        let serialized = serde_json::to_value(&args).unwrap();
        assert!(serialized.get("text").is_some());
        assert!(serialized.get("message").is_none());

        let SurfaceResult::Ok { value, .. } = host.thread_send(&caller, args.clone()).await else {
            panic!("thread_send failed");
        };
        assert_eq!(value["threadId"], child_id.as_str());
        assert_eq!(value["messageId"], value["inputId"]);
        assert_eq!(value["runId"], value["steeredInto"]);
        assert!(value["inputId"].is_string());

        let SurfaceResult::Ok { value: retry, .. } = host.thread_send(&caller, args).await else {
            panic!("keyed retry failed");
        };
        assert_eq!(retry["inputId"], value["inputId"]);
        assert_eq!(retry["deduplicated"], true);
        let lines = host.inner.store.read_after(&parent_id, 0).unwrap();
        let starts: Vec<_> = lines
            .iter()
            .filter_map(|line| match &line.event {
                LogEvent::ChildStarted(start) if start.child_thread_id == child_id => Some(start),
                _ => None,
            })
            .collect();
        assert_eq!(starts.len(), 1);
        assert_eq!(starts[0].task, "Run tests via GOAT 1 alias");

        host.shutdown().await;
    }

    async fn escalation_fixture() -> (tempfile::TempDir, Host, ThreadId, ThreadId, Caller, String) {
        let (dir, host, sender, caller) = make_host();
        let recipient = create_thread(
            &host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::User,
                side_chat_of: None,
                title: "recipient".into(),
                bot_id: None,
                parent: None,
                launched_by: None,
                engine: EngineConfig {
                    interaction_mode: None,
                    provider_instance_id: "codex".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "gpt-5".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::Auto,
                    cwd: dir.path().display().to_string(),
                },
                bot_work_kind: None,
            },
        )
        .unwrap()
        .id;
        let input: goat2_contracts::InputAccepted = serde_json::from_value(json!({
            "inputId":"human-input", "from":{"kind":"user"}, "mode":"followup",
            "text":"please send", "clientRequestId":"human-input"
        }))
        .unwrap();
        host.append(
            &sender,
            vec![
                LogEvent::ThreadChanged(Box::new(goat2_contracts::ThreadChanged {
                    runtime_mode: Some(RuntimeMode::ApprovalRequired),
                    ..Default::default()
                })),
                LogEvent::InputAccepted(input),
                LogEvent::RunStarted(goat2_contracts::RunStarted {
                    run_id: caller.run_id.clone(),
                    input_ids: vec![goat2_contracts::InputId::new("human-input")],
                    generation: 1,
                    engine_ref: None,
                }),
            ],
        )
        .unwrap();
        let args: ThreadSendArgs =
            serde_json::from_value(json!({"threadId":recipient,"text":"approval message"}))
                .unwrap();
        let result = host.thread_send(&caller, args).await;
        let SurfaceResult::NeedsHuman { handoff, next, .. } = result else {
            panic!("interactive escalation must open a human approval: {result:?}");
        };
        assert!(next.is_none());
        let approval = handoff.approval.as_ref().expect("approval binding");
        assert_eq!(approval.request_id, handoff.handoff_id);
        assert_eq!(
            Some(approval.approval_digest.as_str()),
            handoff.handoff_id.strip_prefix("escalation_")
        );
        let fold = host.inner.store.fold(&sender).unwrap();
        assert!(fold.open_requests.iter().any(|request| {
            request.request_id.as_str() == handoff.handoff_id
                && request.kind == goat2_contracts::RequestKind::Approval
        }));
        (dir, host, sender, recipient, caller, handoff.handoff_id)
    }

    async fn resolve_escalation(
        host: &Host,
        sender: &ThreadId,
        request: &str,
        outcome: &str,
        key: &str,
    ) -> crate::api::CommandReply {
        use crate::api::WsHost;
        let frame = serde_json::from_value(json!({"type":"resolve_request", "reqId":key, "clientRequestId":key, "threadId":sender, "requestId":request, "outcome":outcome})).unwrap();
        host.command_from_connection(1, Arc::new(std::sync::atomic::AtomicBool::new(true)), frame)
            .await
    }

    fn delivered(host: &Host, recipient: &ThreadId) -> usize {
        host.inner.store.read_after(recipient, 0).unwrap().iter().filter(|line| matches!(&line.event, LogEvent::InputAccepted(input) if input.text == "approval message")).count()
    }

    #[tokio::test]
    async fn sota7a_approval_request_never_persists_message_text() {
        let (_dir, host, sender, _recipient, _caller, request) = escalation_fixture().await;
        let log = host.inner.store.read_after(&sender, 0).unwrap();
        let opened = log
            .iter()
            .find_map(|line| match &line.event {
                LogEvent::RequestOpened(opened) if opened.request_id.as_str() == request => {
                    Some(opened)
                }
                _ => None,
            })
            .unwrap();
        let serialized = serde_json::to_string(opened).unwrap();
        assert!(
            !serialized.contains("approval message"),
            "approval request leaked the message body"
        );
        assert!(
            !serde_json::to_string(&log)
                .unwrap()
                .contains("approval message"),
            "the sender log leaked the pending message body"
        );
        assert!(serialized.contains("Message SHA-256"));
        assert!(serialized.contains("Message length:"));
        resolve_escalation(&host, &sender, &request, "decline", "privacy-decline")
            .await
            .unwrap();
        let declined_log = host.inner.store.read_after(&sender, 0).unwrap();
        assert!(
            !serde_json::to_string(&declined_log)
                .unwrap()
                .contains("approval message"),
            "the declined request left message text in the log"
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn sota7a_chats_disabled_never_opens_escalation_approval() {
        use goat2_contracts::bot::BotSessionCapabilities as Caps;
        let (_dir, host, _sender, recipient, _caller, _request) = escalation_fixture().await;
        let bot = crate::bot::registry::create_bot(
            &host,
            "no chats".into(),
            "test".into(),
            goat2_contracts::BotFace {
                shape: "circle".into(),
                color: "blue".into(),
                goat: false,
            },
            ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-5".into(),
                options: None,
            },
            goat2_contracts::BotRole::Member,
        )
        .unwrap();
        crate::bot::registry::update_bot(&host, &bot.bot_id, |profile| {
            profile.capabilities = Some(Caps {
                chats: false,
                ..Caps::PERSONAL_CAPABILITIES
            });
        })
        .unwrap();
        let thread = bot.session_thread_id;
        let run_id = RunId::new("no-chats-run");
        let input: goat2_contracts::InputAccepted = serde_json::from_value(json!({
            "inputId":"no-chats-human", "from":{"kind":"user"}, "mode":"followup",
            "text":"please send", "clientRequestId":"no-chats-human"
        }))
        .unwrap();
        host.append(
            &thread,
            vec![
                LogEvent::ThreadChanged(Box::new(goat2_contracts::ThreadChanged {
                    runtime_mode: Some(RuntimeMode::ApprovalRequired),
                    ..Default::default()
                })),
                LogEvent::InputAccepted(input),
                LogEvent::RunStarted(goat2_contracts::RunStarted {
                    run_id: run_id.clone(),
                    input_ids: vec![goat2_contracts::InputId::new("no-chats-human")],
                    generation: 1,
                    engine_ref: None,
                }),
            ],
        )
        .unwrap();
        host.runtime_update(&thread, |rt| {
            rt.kind = Some(ThreadKind::Bot);
            rt.active_run = Some(run_id.clone());
            rt.process_generation = 1;
            rt.session_alive = true;
        });
        let caller = Caller {
            thread_id: thread.clone(),
            run_id,
            process_generation: 1,
            kind: ThreadKind::Bot,
        };
        let args: ThreadSendArgs =
            serde_json::from_value(json!({"threadId":recipient,"text":"hello"})).unwrap();
        let result = host.thread_send(&caller, args).await;
        assert_eq!(
            result.error().map(|e| e.reason.as_str()),
            Some("capability_denied")
        );
        assert!(
            !host
                .inner
                .store
                .fold(&thread)
                .unwrap()
                .open_requests
                .iter()
                .any(|r| r.kind == goat2_contracts::RequestKind::Approval)
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn interactive_escalation_opens_human_approval() {
        let (_dir, host, _sender, recipient, caller, request) = escalation_fixture().await;
        assert_eq!(delivered(&host, &recipient), 0);
        let args: ThreadSendArgs =
            serde_json::from_value(json!({"threadId":recipient,"text":"approval message"}))
                .unwrap();
        let SurfaceResult::NeedsHuman { handoff, .. } = host.thread_send(&caller, args).await
        else {
            panic!("deduplicated request should remain pending")
        };
        assert_eq!(handoff.handoff_id, request);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let path = _dir.path().join("bot/pending_escalations").join(format!(
                "{}.json",
                request.strip_prefix("escalation_").unwrap()
            ));
            assert_eq!(
                std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        host.shutdown().await;
    }

    #[tokio::test]
    async fn escalation_person_approval_delivers_once_and_replay_is_refused() {
        let (_dir, host, sender, recipient, _caller, request) = escalation_fixture().await;
        resolve_escalation(&host, &sender, &request, "accept", "approve-one")
            .await
            .unwrap();
        assert_eq!(delivered(&host, &recipient), 1);
        assert!(
            resolve_escalation(&host, &sender, &request, "accept", "approve-one")
                .await
                .is_err()
        );
        assert!(
            resolve_escalation(&host, &sender, &request, "accept", "approve-two")
                .await
                .is_err()
        );
        assert_eq!(delivered(&host, &recipient), 1);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn escalation_agent_resolution_is_refused() {
        let (_dir, host, sender, recipient, _caller, request) = escalation_fixture().await;
        let resolution = super::super::actor::Resolution {
            request_id: goat2_contracts::RequestId::new(request.clone()),
            outcome: goat2_contracts::RequestOutcome::Accept,
            option_id: None,
            text: None,
            answers: None,
            answered_by: Some("agent".into()),
        };
        let result = super::super::commands::ask(&host, &sender, |tx| {
            super::super::actor::Msg::Resolve(resolution, tx)
        })
        .await;
        assert!(result.is_err());
        let resolution = super::super::actor::Resolution {
            request_id: goat2_contracts::RequestId::new(request.clone()),
            outcome: goat2_contracts::RequestOutcome::Accept,
            option_id: None,
            text: None,
            answers: None,
            answered_by: None,
        };
        let result = super::super::commands::ask(&host, &sender, |tx| {
            super::super::actor::Msg::ResolveWithCeiling(resolution, RuntimeMode::FullAccess, tx)
        })
        .await;
        assert!(
            result.is_err(),
            "an MCP resolver cannot impersonate a person"
        );
        use crate::api::WsHost;
        let frame = serde_json::from_value(json!({"type":"resolve_request", "reqId":"outside", "clientRequestId":"outside", "threadId":sender, "requestId":request, "outcome":"accept"})).unwrap();
        assert!(
            host.command(frame).await.is_err(),
            "an outside caller must not impersonate the person"
        );
        assert_eq!(delivered(&host, &recipient), 0);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn escalation_digest_cannot_overwrite_another_senders_pending_message() {
        let (dir, host, sender, recipient, caller, request) = escalation_fixture().await;
        let other = make_top_level(&host, &dir, "other sender", None);
        let other_caller = Caller {
            thread_id: other,
            ..caller
        };
        let digest = request.strip_prefix("escalation_").unwrap().to_string();
        let result = crate::bot::escalation::open(
            &host,
            &other_caller,
            &recipient,
            "approval message",
            None,
            vec!["runtimeMode".into()],
            digest,
        );
        assert!(result.is_err());
        let pending =
            crate::bot::escalation::load(&host, &goat2_contracts::RequestId::new(request)).unwrap();
        assert_eq!(pending.sender, sender);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn escalation_decline_does_not_deliver() {
        let (_dir, host, sender, recipient, _caller, request) = escalation_fixture().await;
        resolve_escalation(&host, &sender, &request, "decline", "decline")
            .await
            .unwrap();
        assert_eq!(delivered(&host, &recipient), 0);
        assert!(
            resolve_escalation(&host, &sender, &request, "accept", "after-decline")
                .await
                .is_err()
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn escalation_widened_recipient_requires_new_approval() {
        let (_dir, host, sender, recipient, caller, request) = escalation_fixture().await;
        host.append(
            &recipient,
            vec![LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    runtime_mode: Some(RuntimeMode::FullAccess),
                    ..Default::default()
                },
            ))],
        )
        .unwrap();
        assert!(
            resolve_escalation(&host, &sender, &request, "accept", "widened")
                .await
                .is_err()
        );
        assert_eq!(delivered(&host, &recipient), 0);
        // This fixture records a person-started run without a real engine turn. Let the sender
        // actor finish its resolution message, then restore that simulated run for the retry.
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if host
                    .runtime_of(&sender)
                    .is_none_or(|runtime| runtime.active_run.is_none())
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        host.runtime_update(&sender, |runtime| {
            runtime.kind = Some(ThreadKind::User);
            runtime.active_run = Some(caller.run_id.clone());
            runtime.process_generation = caller.process_generation;
            runtime.session_alive = true;
        });
        let args: ThreadSendArgs =
            serde_json::from_value(json!({"threadId":recipient,"text":"approval message"}))
                .unwrap();
        let result = host.thread_send(&caller, args).await;
        let SurfaceResult::NeedsHuman { handoff, .. } = result else {
            panic!("the changed policy must permit a fresh approval: {result:?}")
        };
        assert_ne!(handoff.handoff_id, request);
        assert!(
            resolve_escalation(&host, &sender, &request, "accept", "old-card")
                .await
                .is_err()
        );
        assert_eq!(delivered(&host, &recipient), 0);
        resolve_escalation(
            &host,
            &sender,
            &handoff.handoff_id,
            "accept",
            "fresh-approval",
        )
        .await
        .unwrap();
        assert_eq!(delivered(&host, &recipient), 1);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn escalation_recipient_capability_widening_is_rechecked_at_admission() {
        use goat2_contracts::bot::BotSessionCapabilities as Caps;
        let (_dir, host, sender, _recipient, caller, _request) = escalation_fixture().await;
        let bot = crate::bot::registry::create_bot(
            &host,
            "approval recipient".into(),
            "test".into(),
            goat2_contracts::BotFace {
                shape: "circle".into(),
                color: "blue".into(),
                goat: false,
            },
            ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-5".into(),
                options: None,
            },
            goat2_contracts::BotRole::Member,
        )
        .unwrap();
        crate::bot::registry::update_bot(&host, &bot.bot_id, |profile| {
            profile.capabilities = Some(Caps {
                personal_memory: false,
                ..Caps::PERSONAL_CAPABILITIES
            });
        })
        .unwrap();
        let recipient = bot.session_thread_id;
        host.append(
            &recipient,
            vec![LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    runtime_mode: Some(RuntimeMode::Auto),
                    ..Default::default()
                },
            ))],
        )
        .unwrap();
        let args: ThreadSendArgs =
            serde_json::from_value(json!({"threadId":recipient,"text":"approval message"}))
                .unwrap();
        let SurfaceResult::NeedsHuman { handoff, .. } = host.thread_send(&caller, args).await
        else {
            panic!("approval was not opened")
        };
        let pending = crate::bot::escalation::load(
            &host,
            &goat2_contracts::RequestId::new(handoff.handoff_id),
        )
        .unwrap();
        assert!(crate::bot::escalation::valid_now(&host, &pending));
        crate::bot::registry::update_bot(&host, &bot.bot_id, |profile| {
            profile.capabilities = Some(Caps::PERSONAL_CAPABILITIES)
        })
        .unwrap();
        let input = super::super::actor::NewInput {
            caller_run: None,
            from: goat2_contracts::InputSource::System,
            created_by: Some(goat2_contracts::Actor::Agent),
            sender_thread_id: Some(sender),
            creation_source: Some(goat2_contracts::CreationSource::Mcp),
            text: pending.text.clone(),
            attachments: vec![],
            context_records: vec![],
            mode: Some(goat2_contracts::InputMode::Steer),
            client_request_id: format!("approved-escalation:{}", pending.digest),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            model_override: None,
        };
        let grant = crate::bot::escalation::grant(&pending.digest);
        let result = super::super::commands::ask(&host, &recipient, |tx| {
            super::super::actor::Msg::ApprovedInput(
                Box::new(super::super::actor::ApprovedDelivery {
                    input,
                    pending: Box::new(pending),
                    grant,
                }),
                tx,
            )
        })
        .await;
        assert!(
            result.is_err(),
            "recipient capability widening must invalidate the grant"
        );
        assert_eq!(delivered(&host, &recipient), 0);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn escalation_admission_rechecks_policy_after_approval_precheck() {
        let (_dir, host, sender, recipient, _caller, request) = escalation_fixture().await;
        let pending =
            crate::bot::escalation::load(&host, &goat2_contracts::RequestId::new(request)).unwrap();
        assert!(crate::bot::escalation::valid_now(&host, &pending));
        host.append(
            &recipient,
            vec![LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    runtime_mode: Some(RuntimeMode::FullAccess),
                    ..Default::default()
                },
            ))],
        )
        .unwrap();
        let input = super::super::actor::NewInput {
            caller_run: None,
            from: goat2_contracts::InputSource::System,
            created_by: Some(goat2_contracts::Actor::Agent),
            sender_thread_id: Some(sender),
            creation_source: Some(goat2_contracts::CreationSource::Mcp),
            text: pending.text.clone(),
            attachments: vec![],
            context_records: vec![],
            mode: Some(goat2_contracts::InputMode::Steer),
            client_request_id: format!("approved-escalation:{}", pending.digest),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            model_override: None,
        };
        let grant = crate::bot::escalation::grant(&pending.digest);
        let result = super::super::commands::ask(&host, &recipient, |tx| {
            super::super::actor::Msg::ApprovedInput(
                Box::new(super::super::actor::ApprovedDelivery {
                    input,
                    pending: Box::new(pending),
                    grant,
                }),
                tx,
            )
        })
        .await;
        assert!(
            result.is_err(),
            "the actor must refuse policy changes after precheck"
        );
        assert_eq!(delivered(&host, &recipient), 0);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn escalation_consumed_grant_cannot_deliver() {
        let (_dir, host, sender, recipient, _caller, request) = escalation_fixture().await;
        let pending =
            crate::bot::escalation::load(&host, &goat2_contracts::RequestId::new(request)).unwrap();
        let grant = crate::bot::escalation::grant(&pending.digest);
        assert!(crate::bot::escalation::consume_grant(
            &grant,
            &pending.digest
        ));
        let input = super::super::actor::NewInput {
            caller_run: None,
            from: goat2_contracts::InputSource::System,
            created_by: Some(goat2_contracts::Actor::Agent),
            sender_thread_id: Some(sender),
            creation_source: Some(goat2_contracts::CreationSource::Mcp),
            text: pending.text.clone(),
            attachments: vec![],
            context_records: vec![],
            mode: Some(goat2_contracts::InputMode::Steer),
            client_request_id: format!("approved-escalation:{}", pending.digest),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            model_override: None,
        };
        let result = super::super::commands::ask(&host, &recipient, |tx| {
            super::super::actor::Msg::ApprovedInput(
                Box::new(super::super::actor::ApprovedDelivery {
                    input,
                    pending: Box::new(pending),
                    grant,
                }),
                tx,
            )
        })
        .await;
        assert!(result.is_err());
        assert_eq!(delivered(&host, &recipient), 0);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn escalation_recovers_when_delivery_precedes_resolution() {
        let (_dir, host, sender, recipient, _caller, request) = escalation_fixture().await;
        let pending =
            crate::bot::escalation::load(&host, &goat2_contracts::RequestId::new(request.clone()))
                .unwrap();
        let input = super::super::actor::NewInput {
            caller_run: None,
            from: goat2_contracts::InputSource::System,
            created_by: Some(goat2_contracts::Actor::Agent),
            sender_thread_id: Some(sender.clone()),
            creation_source: Some(goat2_contracts::CreationSource::Mcp),
            text: pending.text.clone(),
            attachments: vec![],
            context_records: vec![],
            mode: Some(goat2_contracts::InputMode::Steer),
            client_request_id: format!("approved-escalation:{}", pending.digest),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            model_override: None,
        };
        let grant = crate::bot::escalation::grant(&pending.digest);
        super::super::commands::ask(&host, &recipient, |tx| {
            super::super::actor::Msg::ApprovedInput(
                Box::new(super::super::actor::ApprovedDelivery {
                    input,
                    pending: Box::new(pending),
                    grant,
                }),
                tx,
            )
        })
        .await
        .unwrap();
        assert_eq!(delivered(&host, &recipient), 1);
        resolve_escalation(&host, &sender, &request, "accept", "recover-approved")
            .await
            .unwrap();
        assert_eq!(delivered(&host, &recipient), 1);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn escalation_expiration_closes_request_and_removes_body() {
        let (dir, host, sender, recipient, _caller, request) = escalation_fixture().await;
        let id = goat2_contracts::RequestId::new(request.clone());
        let mut opened = host
            .inner
            .store
            .fold(&sender)
            .unwrap()
            .open_requests
            .into_iter()
            .find(|r| r.request_id == id)
            .unwrap();
        opened.expires_at = Some("2000-01-01T00:00:00Z".into());
        host.append(
            &sender,
            vec![
                LogEvent::RequestResolved(goat2_contracts::RequestResolved {
                    request_id: id.clone(),
                    outcome: goat2_contracts::RequestOutcome::Cancel,
                    option_id: None,
                    text: None,
                    answers: None,
                }),
                LogEvent::RequestOpened(opened),
            ],
        )
        .unwrap();
        let path = dir.path().join("bot/pending_escalations").join(format!(
            "{}.json",
            request.strip_prefix("escalation_").unwrap()
        ));
        let mut pending: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        pending["expires_ms"] = json!(1);
        std::fs::write(&path, serde_json::to_vec(&pending).unwrap()).unwrap();
        crate::bot::escalation::sweep(&host).await;
        assert!(!path.exists());
        assert!(
            !host
                .inner
                .store
                .fold(&sender)
                .unwrap()
                .open_requests
                .iter()
                .any(|r| r.request_id == id)
        );
        assert_eq!(delivered(&host, &recipient), 0);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn escalation_approval_survives_host_restart() {
        let (dir, host, sender, recipient, _caller, request) = escalation_fixture().await;
        host.shutdown().await;
        drop(host);
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let reopened = Host::open(
            HostOptions::new(
                dir.path().to_path_buf(),
                1,
                "ui-token".into(),
                dir.path().display().to_string(),
            ),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        reopened.set_mcp_url("http://127.0.0.1:1/mcp".into());
        reopened.start(&[]).await.unwrap();
        resolve_escalation(&reopened, &sender, &request, "accept", "restart-approve")
            .await
            .unwrap();
        assert_eq!(delivered(&reopened, &recipient), 1);
        reopened.shutdown().await;
    }

    #[tokio::test]
    async fn isolated_bot_cannot_send_to_personal_bot() {
        let (_dir, host, _, _) = make_host();
        let face = goat2_contracts::BotFace {
            shape: "circle".into(),
            color: "blue".into(),
            goat: false,
        };
        let model = ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-5".into(),
            options: None,
        };
        let main = crate::bot::registry::create_bot(
            &host,
            "main".into(),
            "test".into(),
            face.clone(),
            model.clone(),
            goat2_contracts::BotRole::Main,
        )
        .unwrap();
        let isolated = crate::bot::registry::create_bot(
            &host,
            "isolated".into(),
            "test".into(),
            face.clone(),
            model.clone(),
            goat2_contracts::BotRole::Member,
        )
        .unwrap();
        crate::bot::registry::update_bot(&host, &isolated.bot_id, |b| {
            b.capabilities =
                Some(goat2_contracts::bot::BotSessionCapabilities::NO_PERSONAL_CAPABILITIES)
        })
        .unwrap();
        let run_id = RunId::new("run_isolated");
        host.runtime_update(&isolated.session_thread_id, |rt| {
            rt.kind = Some(ThreadKind::Bot);
            rt.active_run = Some(run_id.clone());
            rt.process_generation = 1;
            rt.session_alive = true;
        });
        let caller = Caller {
            thread_id: isolated.session_thread_id,
            run_id,
            process_generation: 1,
            kind: ThreadKind::Bot,
        };
        let args: ThreadSendArgs =
            serde_json::from_value(json!({"threadId": main.session_thread_id, "text":"hello"}))
                .unwrap();
        let result = host.thread_send(&caller, args).await;
        assert_eq!(
            result.error().map(|e| e.reason.as_str()),
            Some("cross_context_capability_denied")
        );
        let sibling = crate::bot::registry::create_bot(
            &host,
            "other isolated".into(),
            "test".into(),
            face,
            model,
            goat2_contracts::BotRole::Member,
        )
        .unwrap();
        crate::bot::registry::update_bot(&host, &sibling.bot_id, |bot| {
            bot.capabilities =
                Some(goat2_contracts::bot::BotSessionCapabilities::NO_PERSONAL_CAPABILITIES);
        })
        .unwrap();
        let args: ThreadSendArgs =
            serde_json::from_value(json!({"threadId": sibling.session_thread_id, "text":"hello"}))
                .unwrap();
        let chat = host.thread_send(&caller, args).await;
        assert_eq!(
            chat.error().map(|e| e.reason.as_str()),
            Some("capability_denied")
        );
        let memory = host
            .memory_status(&caller, crate::api::MemoryStatusArgs {})
            .await;
        assert!(memory.is_ok());
        let scope = super::caller_bot_memory_scope(&host, &caller);
        assert!(scope.exclude_shared_memory);
        assert!(
            crate::memory::access::authorize_bot_path(&caller.thread_id, &scope, "USER.md")
                .is_err()
        );
        let read_args: ThreadReadArgs =
            serde_json::from_value(json!({"threadId": main.session_thread_id})).unwrap();
        let read = host.thread_read(&caller, read_args).await;
        assert_eq!(
            read.error().map(|e| e.reason.as_str()),
            Some("capability_denied")
        );
        let remote_list = host
            .thread_list(
                &caller,
                ThreadListArgs {
                    host: Some("peer".into()),
                    ..Default::default()
                },
            )
            .await;
        assert_eq!(
            remote_list.error().map(|error| error.reason.as_str()),
            Some("capability_denied")
        );
        let replies = host
            .thread_replies_read(&caller, main.session_thread_id.clone())
            .await;
        assert_eq!(
            replies.error().map(|e| e.reason.as_str()),
            Some("capability_denied")
        );
        assert_eq!(
            host.thread_replies_watch(&caller, &main.session_thread_id)
                .err()
                .map(|e| e.reason),
            Some("capability_denied".into())
        );
        let wait: ThreadWaitArgs = serde_json::from_value(
            json!({"threadId": main.session_thread_id, "returnReply": true}),
        )
        .unwrap();
        let waited = host.thread_wait(&caller, wait).await;
        assert_eq!(
            waited.error().map(|e| e.reason.as_str()),
            Some("capability_denied")
        );
        let diff: crate::api::ThreadTurnDiffArgs = serde_json::from_value(
            json!({"threadId": main.session_thread_id, "fromTurnCount": 0, "toTurnCount": 0}),
        )
        .unwrap();
        let diff = host.thread_turn_diff(&caller, diff).await;
        assert_eq!(
            diff.error().map(|e| e.reason.as_str()),
            Some("capability_denied")
        );
        for (path, args) in [
            ("skill.list", json!({"scope":"global"})),
            ("secret.list", json!({})),
        ] {
            let result = crate::mcp::control_extended::handle_host(&host, &caller, path, args)
                .await
                .unwrap();
            assert_eq!(
                result.error().map(|e| e.reason.as_str()),
                Some("capability_denied")
            );
        }
        let builtins = crate::mcp::control_extended::handle_host(
            &host,
            &caller,
            "skill.list",
            json!({"scope":"built_in"}),
        )
        .await
        .unwrap();
        assert!(builtins.is_ok());
        use crate::api::WsHost;
        let frame = serde_json::from_value(json!({
            "type":"send_input", "reqId":"context-check", "clientRequestId":"context-check",
            "threadId":caller.thread_id, "text":"hello", "mode":"followup",
            "contextRecords":[{"kind":"tab","mentionId":"tab-check","tabId":"tab-check"}]
        }))
        .unwrap();
        let refused = host.command(frame).await.unwrap_err();
        assert!(refused.message.contains("cannot receive personal context"));
        host.shutdown().await;
    }

    #[tokio::test]
    async fn recipient_rechecks_capabilities_after_precheck() {
        use crate::bot::capabilities::{EscalationVerdict, evaluate_message_escalation};
        use crate::core::actor::{Msg, NewInput};
        use crate::core::commands::ask;
        use goat2_contracts::bot::BotSessionCapabilities as Caps;
        use goat2_contracts::{InputMode, InputSource};
        let (_dir, host, _, _) = make_host();
        let face = goat2_contracts::BotFace {
            shape: "circle".into(),
            color: "blue".into(),
            goat: false,
        };
        let model = ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-5".into(),
            options: None,
        };
        let sender = crate::bot::registry::create_bot(
            &host,
            "sender".into(),
            "test".into(),
            face.clone(),
            model.clone(),
            goat2_contracts::BotRole::Member,
        )
        .unwrap();
        let recipient = crate::bot::registry::create_bot(
            &host,
            "recipient".into(),
            "test".into(),
            face,
            model,
            goat2_contracts::BotRole::Main,
        )
        .unwrap();
        let sender_card = host.inner.store.card(&sender.session_thread_id).unwrap();
        let recipient_card = host.inner.store.card(&recipient.session_thread_id).unwrap();
        let run = RunId::new("race-run");
        assert_eq!(
            evaluate_message_escalation(
                &sender_card,
                &recipient_card,
                &run,
                "hello",
                Caps::PERSONAL_CAPABILITIES,
                Caps::PERSONAL_CAPABILITIES,
                None,
                None,
                false,
                false
            ),
            EscalationVerdict::Allow
        );
        crate::bot::registry::update_bot(&host, &sender.bot_id, |b| {
            b.capabilities = Some(Caps::NO_PERSONAL_CAPABILITIES)
        })
        .unwrap();
        let input = NewInput {
            context_records: Vec::new(),
            caller_run: None,
            from: InputSource::System,
            created_by: Some(goat2_contracts::Actor::Agent),
            sender_thread_id: Some(sender.session_thread_id),
            creation_source: Some(goat2_contracts::CreationSource::Mcp),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            text: "hello".into(),
            attachments: Vec::new(),
            mode: Some(InputMode::Followup),
            client_request_id: "capability-race".into(),
            model_override: None,
        };
        let admitted = ask(&host, &recipient.session_thread_id, |tx| {
            Msg::InputWithCeiling(input, recipient_card.engine.runtime_mode.clone(), tx)
        })
        .await;
        assert_eq!(
            admitted.unwrap_err().code,
            crate::api::Reason::CrossContextCapabilityDenied
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn thread_send_refuses_capability_change_before_admission() {
        use crate::api::WsHost;
        use goat2_contracts::bot::BotSessionCapabilities as Caps;
        use std::time::Duration;
        let (_dir, host, _, _) = make_host();
        let face = goat2_contracts::BotFace {
            shape: "circle".into(),
            color: "blue".into(),
            goat: false,
        };
        let model = ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-5".into(),
            options: None,
        };
        let sender = crate::bot::registry::create_bot(
            &host,
            "sender".into(),
            "test".into(),
            face.clone(),
            model.clone(),
            goat2_contracts::BotRole::Member,
        )
        .unwrap();
        let recipient = crate::bot::registry::create_bot(
            &host,
            "recipient".into(),
            "test".into(),
            face,
            model,
            goat2_contracts::BotRole::Main,
        )
        .unwrap();
        let run_id = RunId::new("real-send-race");
        host.runtime_update(&sender.session_thread_id, |rt| {
            rt.kind = Some(ThreadKind::Bot);
            rt.active_run = Some(run_id.clone());
            rt.process_generation = 1;
            rt.session_alive = true;
        });
        let caller = Caller {
            thread_id: sender.session_thread_id.clone(),
            run_id,
            process_generation: 1,
            kind: ThreadKind::Bot,
        };
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        super::super::commands::MEMORY_TEST_PAUSE
            .lock()
            .unwrap()
            .insert(
                format!("send-capability-pause:{}", caller.thread_id),
                super::super::commands::MergeTestPause {
                    entered: entered_tx,
                    release: release_rx,
                },
            );
        let sending_host = host.clone();
        let target = recipient.session_thread_id.clone();
        let send = tokio::spawn(async move {
            let args: ThreadSendArgs =
                serde_json::from_value(json!({"threadId": target, "text":"race message"})).unwrap();
            sending_host.thread_send(&caller, args).await
        });
        tokio::time::timeout(Duration::from_secs(10), entered_rx)
            .await
            .expect("send reached precheck")
            .unwrap();
        host.command(goat2_contracts::ClientFrame::UpdateBot {
            capabilities: Some(Caps::NO_PERSONAL_CAPABILITIES),
            req_id: "race-update".into(),
            client_request_id: "race-update".into(),
            bot_id: sender.bot_id,
            name: None,
            purpose: None,
            face: None,
            default_model_selection: None,
            instructions: None,
            exclude_shared_memory: None,
            tools: None,
            approved_fallbacks: None,
        })
        .await
        .unwrap();
        release_tx.send(()).unwrap();
        let result = tokio::time::timeout(Duration::from_secs(10), send)
            .await
            .expect("send finished")
            .unwrap();
        // Narrowing the sender bot stops its running work (bot::tools::stop_for_capabilities), so
        // the paused send meets a stopped run before its capability recheck; the admission-time
        // recheck itself is covered by the test above.
        assert_eq!(
            result.error().map(|e| e.reason.as_str()),
            Some("no_active_run")
        );
        assert!(host.inner.store.read_after(&recipient.session_thread_id, 0).unwrap().iter().all(|line| !matches!(&line.event, LogEvent::InputAccepted(input) if input.text == "race message")));
        host.shutdown().await;
    }

    #[tokio::test]
    async fn vault_access_serializes_with_capability_revocation() {
        use crate::api::WsHost;
        use goat2_contracts::bot::BotSessionCapabilities as Caps;
        use std::time::Duration;
        let (_dir, host, _, _) = make_host();
        let bot = crate::bot::registry::create_bot(
            &host,
            "vault".into(),
            "test".into(),
            goat2_contracts::BotFace {
                shape: "circle".into(),
                color: "blue".into(),
                goat: false,
            },
            ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-5".into(),
                options: None,
            },
            goat2_contracts::BotRole::Member,
        )
        .unwrap();
        let crate::screen::supervisor::VaultAccess::Granted(permit) =
            crate::bot::capabilities::try_vault_access(&host, &bot.session_thread_id)
        else {
            panic!("vault initially allowed");
        };
        let mut caps = Caps::PERSONAL_CAPABILITIES;
        caps.personal_vaults = false;
        assert!(
            tokio::time::timeout(
                Duration::from_millis(100),
                host.inner.memory.send_fence_pause()
            )
            .await
            .is_err(),
            "a vault operation did not hold the policy fence"
        );
        drop(permit);
        let policy_update = host.inner.memory.send_fence_pause().await.unwrap();
        assert!(matches!(
            crate::bot::capabilities::try_vault_access(&host, &bot.session_thread_id),
            crate::screen::supervisor::VaultAccess::Busy
        ));
        drop(policy_update);
        host.command(goat2_contracts::ClientFrame::UpdateBot {
            capabilities: Some(caps),
            req_id: "vault-revoke".into(),
            client_request_id: "vault-revoke".into(),
            bot_id: bot.bot_id,
            name: None,
            purpose: None,
            face: None,
            default_model_selection: None,
            instructions: None,
            exclude_shared_memory: None,
            tools: None,
            approved_fallbacks: None,
        })
        .await
        .unwrap();
        assert!(matches!(
            crate::bot::capabilities::try_vault_access(&host, &bot.session_thread_id),
            crate::screen::supervisor::VaultAccess::Denied
        ));
        let caller = Caller {
            thread_id: bot.session_thread_id.clone(),
            run_id: RunId::new("vault-run"),
            process_generation: 1,
            kind: ThreadKind::Bot,
        };
        let result = host
            .finish_secret_handoff(
                &caller,
                &goat2_contracts::RequestId::new("saved-secret"),
                Some(goat2_contracts::SecretDelivery::File),
                &goat2_contracts::RequestOutcome::Saved,
            )
            .await;
        assert_eq!(
            result.error().map(|error| error.reason.as_str()),
            Some("capability_denied")
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn child_inherits_the_parent_capability_ceiling() {
        let (dir, host, _, _) = make_host();
        let bot = crate::bot::registry::create_bot(
            &host,
            "isolated".into(),
            "test".into(),
            goat2_contracts::BotFace {
                shape: "circle".into(),
                color: "blue".into(),
                goat: false,
            },
            ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-5".into(),
                options: None,
            },
            goat2_contracts::BotRole::Member,
        )
        .unwrap();
        crate::bot::registry::update_bot(&host, &bot.bot_id, |b| {
            b.capabilities =
                Some(goat2_contracts::bot::BotSessionCapabilities::NO_PERSONAL_CAPABILITIES)
        })
        .unwrap();
        let child = make_child(&host, &dir, &bot.session_thread_id, "child", None);
        let grandchild = make_child(&host, &dir, &child, "grandchild", None);
        assert_eq!(
            crate::bot::capabilities::effective_thread_capabilities(&host, &child),
            goat2_contracts::bot::BotSessionCapabilities::NO_PERSONAL_CAPABILITIES
        );
        assert_eq!(
            crate::bot::capabilities::effective_thread_capabilities(&host, &grandchild),
            goat2_contracts::bot::BotSessionCapabilities::NO_PERSONAL_CAPABILITIES
        );
        crate::bot::registry::update_bot(&host, &bot.bot_id, |b| {
            b.capabilities =
                Some(goat2_contracts::bot::BotSessionCapabilities::PERSONAL_CAPABILITIES)
        })
        .unwrap();
        assert_eq!(
            crate::bot::capabilities::effective_thread_capabilities(&host, &bot.session_thread_id),
            goat2_contracts::bot::BotSessionCapabilities::PERSONAL_CAPABILITIES,
            "the parent really did widen"
        );
        assert_eq!(
            crate::bot::capabilities::effective_thread_capabilities(&host, &child),
            goat2_contracts::bot::BotSessionCapabilities::NO_PERSONAL_CAPABILITIES,
            "a child keeps its spawn ceiling when its parent is widened"
        );
        host.shutdown().await;
        drop(host);
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let reopened = Host::open(
            HostOptions::new(
                dir.path().to_path_buf(),
                1,
                "ui-token".into(),
                dir.path().display().to_string(),
            ),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        reopened.set_mcp_url("http://127.0.0.1:1/mcp".into());
        reopened.start(&[]).await.unwrap();
        assert_eq!(
            crate::bot::capabilities::effective_thread_capabilities(&reopened, &child),
            goat2_contracts::bot::BotSessionCapabilities::NO_PERSONAL_CAPABILITIES,
            "the captured ceiling survives a host restart"
        );
        reopened.shutdown().await;
    }

    #[tokio::test]
    async fn explicit_and_legacy_memory_isolation_have_the_same_scope() {
        use goat2_contracts::bot::BotSessionCapabilities as Caps;
        let (_dir, host, _, _) = make_host();
        let bot = crate::bot::registry::create_bot(
            &host,
            "legacy".into(),
            "test".into(),
            goat2_contracts::BotFace {
                shape: "circle".into(),
                color: "blue".into(),
                goat: false,
            },
            ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-5".into(),
                options: None,
            },
            goat2_contracts::BotRole::Member,
        )
        .unwrap();
        crate::bot::registry::update_bot(&host, &bot.bot_id, |b| b.exclude_shared_memory = true)
            .unwrap();
        assert!(
            !crate::bot::capabilities::effective_thread_capabilities(&host, &bot.session_thread_id)
                .personal_memory
        );
        let caller = Caller {
            thread_id: bot.session_thread_id.clone(),
            run_id: RunId::new("scope"),
            process_generation: 1,
            kind: ThreadKind::Bot,
        };
        let legacy_scope = super::caller_bot_memory_scope(&host, &caller);
        assert!(legacy_scope.exclude_shared_memory);
        let own = format!("bots/{}/MEMORY.md", bot.bot_id);
        let own_path = host.inner.memory.memory_root().join(&own);
        std::fs::create_dir_all(own_path.parent().unwrap()).unwrap();
        std::fs::write(&own_path, "- BOT_LOCAL_SCOPE_TEST\n").unwrap();
        assert!(
            crate::memory::access::authorize_bot_path(&caller.thread_id, &legacy_scope, &own)
                .is_ok()
        );
        assert!(
            crate::memory::access::authorize_bot_path(&caller.thread_id, &legacy_scope, "USER.md")
                .is_err()
        );
        let legacy_read = host
            .memory_read(
                &caller,
                crate::api::MemoryReadArgs {
                    path: own.clone(),
                    include_history: None,
                },
            )
            .await;
        assert!(
            legacy_read.is_ok(),
            "legacy bot-local memory should be readable: {legacy_read:?}"
        );
        let edit = |path: String, content: &str| crate::api::MemoryEditArgs {
            path,
            content: content.into(),
            base_revision: None,
            allow_shrink: None,
            source_id: None,
            client_request_id: None,
        };
        let legacy_write = host
            .memory_edit(&caller, edit(own.clone(), "- legacy bot-local note\n"))
            .await;
        assert!(
            legacy_write.is_ok(),
            "legacy bot-local memory should be writable: {legacy_write:?}"
        );
        let caps = Caps {
            personal_memory: false,
            ..Caps::PERSONAL_CAPABILITIES
        };
        crate::bot::registry::update_bot(&host, &bot.bot_id, |b| {
            b.exclude_shared_memory = false;
            b.capabilities = Some(caps);
        })
        .unwrap();
        let explicit_scope = super::caller_bot_memory_scope(&host, &caller);
        assert_eq!(legacy_scope, explicit_scope);
        assert!(
            crate::memory::access::authorize_bot_path(&caller.thread_id, &explicit_scope, &own)
                .is_ok()
        );
        assert!(
            crate::memory::access::authorize_bot_path(
                &caller.thread_id,
                &explicit_scope,
                "USER.md"
            )
            .is_err()
        );
        let explicit_read = host
            .memory_read(
                &caller,
                crate::api::MemoryReadArgs {
                    path: own.clone(),
                    include_history: None,
                },
            )
            .await;
        assert!(
            explicit_read.is_ok(),
            "explicit isolation should preserve bot-local memory: {explicit_read:?}"
        );
        let explicit_write = host
            .memory_edit(&caller, edit(own, "- explicit bot-local note\n"))
            .await;
        assert!(
            explicit_write.is_ok(),
            "explicit isolation should permit bot-local writes: {explicit_write:?}"
        );
        let shared_write = host
            .memory_edit(&caller, edit("USER.md".into(), "- forbidden shared note\n"))
            .await;
        assert_eq!(
            shared_write.error().map(|e| e.reason.as_str()),
            Some("capability_denied")
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn escalation_digest_binds_run_recipient_and_message() {
        use crate::bot::capabilities::{EscalationVerdict, evaluate_message_escalation};
        use goat2_contracts::bot::{BotSessionCapabilities as Caps, BotToolAllowlist, BotTools};
        let (dir, host, parent, caller) = make_host();
        let child = make_child(&host, &dir, &parent, "child", None);
        let sender = host.inner.store.card(&parent).unwrap();
        let mut recipient = host.inner.store.card(&child).unwrap();
        recipient.engine.runtime_mode = RuntimeMode::FullAccess;
        let tools = BotTools {
            mcp_servers: BotToolAllowlist::Only(vec![]),
            skills: BotToolAllowlist::Only(vec![]),
        };
        let evaluate = |message: &str| {
            evaluate_message_escalation(
                &sender,
                &recipient,
                &caller.run_id,
                message,
                Caps::NO_PERSONAL_CAPABILITIES,
                Caps::PERSONAL_CAPABILITIES,
                Some(&tools),
                None,
                false,
                true,
            )
        };
        let EscalationVerdict::NeedsHumanApproval(first) = evaluate("hello") else {
            panic!("expected approval")
        };
        let EscalationVerdict::NeedsHumanApproval(repeat) = evaluate("hello") else {
            panic!("expected approval")
        };
        let EscalationVerdict::NeedsHumanApproval(changed) = evaluate("changed") else {
            panic!("expected approval")
        };
        assert_eq!(first.approval_digest, repeat.approval_digest);
        assert_ne!(first.approval_digest, changed.approval_digest);
        assert_eq!(first.approval_digest.len(), 64);
        assert!(first.escalated_axes.contains(&"runtimeMode".to_owned()));
        assert!(first.escalated_axes.contains(&"personalMemory".to_owned()));
        assert!(first.escalated_axes.contains(&"tools".to_owned()));
        host.shutdown().await;
    }

    #[tokio::test]
    async fn plan_worker_can_only_send_to_direct_parent() {
        let (dir, host, parent, _) =
            make_host_with_plan(tempfile::tempdir().unwrap(), Default::default(), true);
        let worker = create_thread(
            &host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::Worker,
                side_chat_of: None,
                title: "plan worker".into(),
                bot_id: None,
                parent: Some(ParentRef {
                    thread_id: parent.clone(),
                    by_item_id: ItemId::new("plan-item"),
                }),
                launched_by: None,
                engine: EngineConfig {
                    interaction_mode: Some(goat2_contracts::ProviderInteractionMode::Plan),
                    provider_instance_id: "codex".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "gpt-5".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::Auto,
                    cwd: dir.path().display().to_string(),
                },
                bot_work_kind: None,
            },
        )
        .unwrap()
        .id;
        let sibling = make_child(&host, &dir, &parent, "sibling", None);
        let run_id = RunId::new("plan-worker-run");
        host.runtime_update(&worker, |rt| {
            rt.kind = Some(ThreadKind::Worker);
            rt.active_run = Some(run_id.clone());
            rt.process_generation = 1;
            rt.session_alive = true;
        });
        let caller = Caller {
            thread_id: worker,
            run_id,
            process_generation: 1,
            kind: ThreadKind::Worker,
        };
        let send = |id: &ThreadId| {
            serde_json::from_value::<ThreadSendArgs>(json!({"threadId":id,"text":"hello"})).unwrap()
        };
        let rejected = host.thread_send(&caller, send(&sibling)).await;
        assert_eq!(
            rejected.error().map(|e| e.reason.as_str()),
            Some("read_only_worker_parent_only")
        );
        let parent_result = host.thread_send(&caller, send(&parent)).await;
        assert!(
            parent_result.is_ok(),
            "parent send failed: {parent_result:?}"
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn thread_list_returns_both_threads_and_children_includes_launched_and_filters() {
        let (dir, host, parent_id, caller) = make_host();
        let child_id = make_child(&host, &dir, &parent_id, "Subagent Alpha", None);
        let alpha_peer = make_top_level(
            &host,
            &dir,
            "Checkout Bug Investigation",
            Some(ProjectId::new("proj-alpha")),
        );
        let beta_peer = make_top_level(
            &host,
            &dir,
            "Billing Cleanup",
            Some(ProjectId::new("proj-beta")),
        );

        // Launch a local top-level thread via thread.launch so it shows up in default thread.list.
        let launched_res = host
            .thread_launch(
                &caller,
                ThreadLaunchArgs {
                    capabilities: None,
                    interaction_mode: None,
                    title: "Launched Local Thread".into(),
                    host: None,
                    project_id: None,
                    cwd: Some(dir.path().display().to_string()),
                    scratch: None,
                    generate_title: None,
                    model_selection: None,
                    runtime_mode: None,
                    workspace_strategy: None,
                    message: None,
                    notify_on_completion: None,
                    report_delivery: None,
                    client_request_id: Some("launch-local-1".into()),
                    bot_work_kind: None,
                    attachments: None,
                },
            )
            .await;
        let SurfaceResult::Ok {
            value: launched, ..
        } = launched_res
        else {
            panic!("thread_launch failed: {launched_res:?}");
        };
        let launched_id = launched["threadId"].as_str().unwrap().to_owned();

        // Default child-listing mode includes direct children AND locally launched threads, and returns both `children` and `threads`.
        let SurfaceResult::Ok {
            value: default_list,
            ..
        } = host.thread_list(&caller, ThreadListArgs::default()).await
        else {
            panic!("default thread_list failed");
        };
        assert_eq!(default_list["children"], default_list["threads"]);
        let default_ids: BTreeSet<String> = default_list["threads"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["threadId"].as_str().unwrap().to_owned())
            .collect();
        assert!(default_ids.contains(child_id.as_str()), "{default_ids:?}");
        assert!(default_ids.contains(&launched_id), "{default_ids:?}");
        assert!(!default_ids.contains(alpha_peer.as_str()));

        // Project-scoped filter with projectId excludes workers by default.
        let SurfaceResult::Ok {
            value: beta_list, ..
        } = host
            .thread_list(
                &caller,
                serde_json::from_value(json!({ "projectId": "proj-beta" })).unwrap(),
            )
            .await
        else {
            panic!("projectId thread_list failed");
        };
        let beta_ids: Vec<&str> = beta_list["threads"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["threadId"].as_str().unwrap())
            .collect();
        assert_eq!(beta_ids, vec![beta_peer.as_str()]);

        // allProjects + titleContains matches across projects case-insensitively.
        let SurfaceResult::Ok {
            value: search_list, ..
        } = host
            .thread_list(
                &caller,
                serde_json::from_value(json!({
                    "allProjects": true,
                    "titleContains": "checkout"
                }))
                .unwrap(),
            )
            .await
        else {
            panic!("allProjects + titleContains thread_list failed");
        };
        let found_ids: Vec<&str> = search_list["threads"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["threadId"].as_str().unwrap())
            .collect();
        assert_eq!(found_ids, vec![alpha_peer.as_str()]);

        host.shutdown().await;
    }

    #[tokio::test]
    async fn thread_read_supports_before_position_alias_tail_and_own_thread() {
        let (_dir, host, parent_id, caller) = make_host();
        for n in 1..=4 {
            host.append(
                &parent_id,
                vec![LogEvent::UserNotified(UserNotified {
                    stall: None,
                    run_id: Some(caller.run_id.clone()),
                    kind: NotifyKind::Ack,
                    text: format!("note-{n}"),
                    source: None,
                })],
            )
            .unwrap();
        }

        // Read own thread using `tail`.
        let args: ThreadReadArgs = serde_json::from_value(json!({
            "threadId": parent_id,
            "tail": 2
        }))
        .unwrap();
        let SurfaceResult::Ok { value: page1, .. } = host.thread_read(&caller, args).await else {
            panic!("own thread_read failed");
        };
        assert_eq!(page1["card"]["threadId"], parent_id.as_str());
        assert_eq!(page1["thread"], page1["card"]);
        let lines1 = page1["lines"].as_array().unwrap();
        assert_eq!(lines1.len(), 2);
        let first_seq = lines1[0]["seq"].as_u64().unwrap();

        // Read earlier page using GOAT 1 `beforePosition` alias.
        let args2: ThreadReadArgs = serde_json::from_value(json!({
            "threadId": parent_id,
            "beforePosition": first_seq,
            "limit": 2
        }))
        .unwrap();
        assert_eq!(args2.before, Some(first_seq));
        let SurfaceResult::Ok { value: page2, .. } = host.thread_read(&caller, args2).await else {
            panic!("beforePosition thread_read failed");
        };
        let lines2 = page2["lines"].as_array().unwrap();
        assert!(!lines2.is_empty());
        assert!(
            lines2
                .iter()
                .all(|l| l["seq"].as_u64().unwrap() < first_seq)
        );

        host.shutdown().await;
    }

    #[tokio::test]
    async fn decision_request_creates_durable_decision_with_valid_profile_and_clean_return() {
        let (_dir, host, parent_id, caller) = make_host();
        let args = DecisionRequestArgs {
            title: "Ship release candidate?".into(),
            context: "All integration checks passed except one flaky timeout.".into(),
            options: vec![
                DecisionOption {
                    id: "ship".into(),
                    label: "Ship now".into(),
                    consequence: "Cuts RC immediately.".into(),
                },
                DecisionOption {
                    id: "hold".into(),
                    label: "Hold".into(),
                    consequence: String::new(),
                },
            ],
            recommended: Some("ship".into()),
            required_profile: Some("owner".into()),
            expires_at: None,
            client_request_id: Some("dec-rc-1".into()),
        };

        // Unknown requiredProfile must be rejected before creating any request.
        let mut bad_profile = args.clone();
        bad_profile.required_profile = Some("unknown-profile".into());
        bad_profile.client_request_id = Some("dec-rc-bad-profile".into());
        let SurfaceResult::Error { error } = host.decision_request(&caller, bad_profile).await
        else {
            panic!("invalid requiredProfile must fail");
        };
        assert_eq!(error.code, ErrorCode::InvalidRequest);
        assert_eq!(error.reason, "invalid_params");

        // Blank requiredProfile must also be rejected.
        let mut blank_profile = args.clone();
        blank_profile.required_profile = Some("   ".into());
        blank_profile.client_request_id = Some("dec-rc-blank-profile".into());
        let SurfaceResult::Error { error } = host.decision_request(&caller, blank_profile).await
        else {
            panic!("blank requiredProfile must fail");
        };
        assert_eq!(error.code, ErrorCode::InvalidRequest);

        let SurfaceResult::Ok { value, .. } = host.decision_request(&caller, args.clone()).await
        else {
            panic!("decision_request must return Ok with durable decision id and item");
        };
        let decision_id = value["id"].as_str().expect("decision id");
        let request_id = value["requestId"].as_str().expect("requestId");
        assert_eq!(decision_id, format!("decision:{parent_id}:{request_id}"));
        assert_eq!(value["status"], "open");
        assert_eq!(value["requiredProfile"], "owner");
        assert_eq!(value["item"]["id"], decision_id);

        // Returned decision id is directly readable through decision.read.
        let read_res = host
            .decision_read(
                &caller,
                crate::bot::decisions::DecisionReadArgs {
                    id: decision_id.to_owned(),
                    host: None,
                },
            )
            .await;
        assert!(read_res.is_ok(), "decision.read failed: {read_res:?}");

        let fold = host.inner.store.fold(&parent_id).unwrap();
        let open = fold
            .open_requests
            .iter()
            .find(|r| r.request_id.as_str() == request_id)
            .expect("durable decision request must be open in fold");
        assert_eq!(open.kind, RequestKind::Decision);
        assert!(open.context.as_deref().unwrap_or("").contains("owner"));

        // Omitting requiredProfile must omit the key from the response rather than fabricating one.
        let mut without_profile = args.clone();
        without_profile.required_profile = None;
        without_profile.client_request_id = Some("dec-rc-no-profile".into());
        let SurfaceResult::Ok {
            value: no_prof_val, ..
        } = host.decision_request(&caller, without_profile).await
        else {
            panic!("decision_request without requiredProfile must succeed");
        };
        assert!(
            no_prof_val.get("requiredProfile").is_none(),
            "omitted requiredProfile must not be fabricated in response: {no_prof_val}"
        );

        // Idempotent replay with same key + different payload must fail with idempotency_mismatch.
        let mut mismatched = args.clone();
        mismatched.title = "Different decision title".into();
        let SurfaceResult::Error { error } = host.decision_request(&caller, mismatched).await
        else {
            panic!("reusing clientRequestId with different payload must conflict");
        };
        assert_eq!(error.code, ErrorCode::Conflict);
        assert_eq!(error.reason, "idempotency_mismatch");

        // Unknown recommended option id must be rejected.
        let mut bad_rec = args.clone();
        bad_rec.client_request_id = Some("dec-rc-bad-rec".into());
        bad_rec.recommended = Some("does-not-exist".into());
        let SurfaceResult::Error { error } = host.decision_request(&caller, bad_rec).await else {
            panic!("invalid recommended option must fail");
        };
        assert_eq!(error.code, ErrorCode::InvalidRequest);

        // Retry with same clientRequestId returns the same decision idempotently.
        let SurfaceResult::Ok {
            value: retry_val, ..
        } = host.decision_request(&caller, args).await
        else {
            panic!("retry decision_request must return Ok");
        };
        assert_eq!(retry_val["id"], decision_id);
        assert_eq!(retry_val["requestId"], request_id);

        host.shutdown().await;
    }

    #[tokio::test]
    async fn thread_read_honors_view_run_limit_and_max_chars_per_item() {
        let (_dir, host, parent_id, caller) = make_host();
        for (idx, run_name) in ["run_1", "run_2", "run_3"].into_iter().enumerate() {
            host.append(
                &parent_id,
                vec![LogEvent::UserNotified(UserNotified {
                    stall: None,
                    run_id: Some(RunId::new(run_name)),
                    kind: NotifyKind::Ack,
                    text: format!("message-{idx}-{}", "x".repeat(40)),
                    source: None,
                })],
            )
            .unwrap();
        }

        // Invalid view is rejected rather than silently ignored.
        let bad_view: ThreadReadArgs = serde_json::from_value(json!({
            "threadId": parent_id,
            "view": "unknown_mode"
        }))
        .unwrap();
        let SurfaceResult::Error { error } = host.thread_read(&caller, bad_view).await else {
            panic!("invalid view must fail");
        };
        assert_eq!(error.code, ErrorCode::InvalidRequest);

        // Summary view omits timeline lines and includes summaryDigest.
        let summary_args: ThreadReadArgs = serde_json::from_value(json!({
            "threadId": parent_id,
            "view": "summary"
        }))
        .unwrap();
        let SurfaceResult::Ok {
            value: summary_val, ..
        } = host.thread_read(&caller, summary_args).await
        else {
            panic!("summary view failed");
        };
        assert_eq!(summary_val["view"], "summary");
        assert_eq!(summary_val["lines"].as_array().unwrap().len(), 0);
        assert!(summary_val["summaryDigest"].is_object());

        // runLimit restricts lines to newest N runs and maxCharsPerItem truncates item text.
        let filtered_args: ThreadReadArgs = serde_json::from_value(json!({
            "threadId": parent_id,
            "view": "messages",
            "runLimit": 1,
            "maxCharsPerItem": 12
        }))
        .unwrap();
        let SurfaceResult::Ok {
            value: filtered_val,
            ..
        } = host.thread_read(&caller, filtered_args).await
        else {
            panic!("filtered thread_read failed");
        };
        let lines = filtered_val["lines"].as_array().unwrap();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0]["runId"], "run_3");
        assert!(lines[0]["text"].as_str().unwrap().chars().count() <= 12);
        assert_eq!(filtered_val["hasMore"], true);

        host.shutdown().await;
    }

    #[tokio::test]
    async fn thread_wait_honors_run_id_and_until_delegated_work_settled() {
        let (dir, host, parent_id, caller) = make_host();
        let child_id = make_child(&host, &dir, &parent_id, "Wait Child", None);
        let run_done = RunId::new("run_child_done");
        host.append(
            &child_id,
            vec![
                LogEvent::RunStarted(goat2_contracts::RunStarted {
                    run_id: run_done.clone(),
                    input_ids: Vec::new(),
                    generation: 1,
                    engine_ref: None,
                }),
                LogEvent::RunFinished(goat2_contracts::RunFinished {
                    run_id: run_done.clone(),
                    outcome: goat2_contracts::RunOutcome::Completed,
                    reason: None,
                    stopped_by: None,
                    token_usage: None,
                    model_unavailable: None,
                }),
            ],
        )
        .unwrap();

        // Unknown explicit runId returns NotFound/run_not_found instead of idle.
        let SurfaceResult::Error { error } = host
            .thread_wait(
                &caller,
                ThreadWaitArgs {
                    thread_id: child_id.clone(),
                    timeout_ms: Some(100),
                    host: None,
                    run_id: Some(RunId::new("run_missing")),
                    until_delegated_work_settled: None,
                    after_seq: None,
                    input_id: None,
                    return_reply: None,
                },
            )
            .await
        else {
            panic!("unknown runId must fail");
        };
        assert_eq!(error.code, ErrorCode::NotFound);
        assert_eq!(error.reason, "run_not_found");

        // Known finished runId returns completed immediately and honors untilDelegatedWorkSettled.
        let SurfaceResult::Ok { value, .. } = host
            .thread_wait(
                &caller,
                ThreadWaitArgs {
                    thread_id: child_id.clone(),
                    timeout_ms: Some(100),
                    host: None,
                    run_id: Some(run_done.clone()),
                    until_delegated_work_settled: Some(true),
                    after_seq: None,
                    input_id: None,
                    return_reply: None,
                },
            )
            .await
        else {
            panic!("finished runId wait must succeed");
        };
        assert_eq!(value["released"], "completed");
        assert_eq!(value["runId"], run_done.as_str());
        assert_eq!(value["delegatedWorkSettled"], true);

        host.shutdown().await;
    }

    #[tokio::test]
    async fn report_result_validates_and_preserves_metadata_and_run_id() {
        let (dir, host, parent_id, _caller) = make_host();
        let child_id = make_child(&host, &dir, &parent_id, "Worker Child", None);
        let worker_run = RunId::new("run_worker_1");
        host.runtime_update(&child_id, |rt| {
            rt.kind = Some(ThreadKind::Worker);
            rt.active_run = Some(worker_run.clone());
            rt.session_alive = true;
            rt.process_generation = 1;
        });
        let worker_caller = Caller {
            thread_id: child_id.clone(),
            run_id: worker_run.clone(),
            kind: ThreadKind::Worker,
            process_generation: 1,
        };

        // Mismatched runId is rejected.
        let SurfaceResult::Error { error } = host
            .report_result(
                &worker_caller,
                ReportResultArgs {
                    outcome: ReportOutcome::Succeeded,
                    summary: "Done".into(),
                    branch: None,
                    commits: None,
                    pull_requests: None,
                    tests: None,
                    run_id: Some(RunId::new("run_other")),
                },
            )
            .await
        else {
            panic!("mismatched runId must fail");
        };
        assert_eq!(error.code, ErrorCode::InvalidRequest);
        assert_eq!(error.reason, "invalid_run");

        // Invalid commit SHA is rejected.
        let SurfaceResult::Error { error } = host
            .report_result(
                &worker_caller,
                ReportResultArgs {
                    outcome: ReportOutcome::Succeeded,
                    summary: "Done".into(),
                    branch: None,
                    commits: Some(vec!["not-hex!".into()]),
                    pull_requests: None,
                    tests: None,
                    run_id: None,
                },
            )
            .await
        else {
            panic!("invalid commit must fail");
        };
        assert_eq!(error.code, ErrorCode::InvalidRequest);

        // Valid metadata is recorded into the worker's report summary and echoed.
        let SurfaceResult::Ok { value, .. } = host
            .report_result(
                &worker_caller,
                ReportResultArgs {
                    outcome: ReportOutcome::Succeeded,
                    summary: "Implemented fixes.".into(),
                    branch: Some("feat/mcp-fixes".into()),
                    commits: Some(vec!["deadbeef".into()]),
                    pull_requests: Some(vec!["https://github.com/acme/repo/pull/99".into()]),
                    tests: Some(vec!["cargo test -p goat2-host".into()]),
                    run_id: Some(worker_run.clone()),
                },
            )
            .await
        else {
            panic!("valid report_result must succeed");
        };
        assert_eq!(value["recorded"], true);
        assert_eq!(value["branch"], "feat/mcp-fixes");
        assert_eq!(value["commits"], json!(["deadbeef"]));
        let stored = host.runtime_of(&child_id).and_then(|rt| rt.report).unwrap();
        assert!(stored.1.contains("Branch: feat/mcp-fixes"));
        assert!(stored.1.contains("Commits: deadbeef"));
        assert!(stored.1.contains("https://github.com/acme/repo/pull/99"));
        assert!(stored.1.contains("cargo test -p goat2-host"));
        let lines = host.inner.store.read_after(&child_id, 0).unwrap();
        let report = lines
            .iter()
            .find_map(|line| match &line.event {
                LogEvent::ThreadChanged(change) => change.report.as_ref().and_then(|r| r.as_ref()),
                _ => None,
            })
            .expect("successful report must be appended to the child log");
        assert_eq!(report.run_id, worker_run);
        assert_eq!(
            report.outcome,
            goat2_contracts::ThreadReportOutcome::Succeeded
        );
        assert_eq!(report.summary, stored.1);

        host.shutdown().await;
    }

    #[tokio::test]
    async fn report_result_append_failure_is_not_acknowledged() {
        let (dir, host, parent_id, _caller) = make_host_with_faults(goat2_thread_store::Faults {
            fail_log_syncs: true,
            ..Default::default()
        });
        let child_id = make_child(&host, &dir, &parent_id, "Failed Report Child", None);
        let worker_run = RunId::new("run_worker_report_failure");
        host.runtime_update(&child_id, |rt| {
            rt.kind = Some(ThreadKind::Worker);
            rt.active_run = Some(worker_run.clone());
            rt.session_alive = true;
            rt.process_generation = 1;
        });
        let caller = Caller {
            thread_id: child_id.clone(),
            run_id: worker_run,
            kind: ThreadKind::Worker,
            process_generation: 1,
        };
        let result = host
            .report_result(
                &caller,
                ReportResultArgs {
                    outcome: ReportOutcome::Blocked,
                    summary: "must not acknowledge".into(),
                    branch: None,
                    commits: None,
                    pull_requests: None,
                    tests: None,
                    run_id: None,
                },
            )
            .await;
        assert!(matches!(result, SurfaceResult::Error { .. }), "{result:?}");
        assert!(
            host.runtime_of(&child_id)
                .and_then(|rt| rt.report)
                .is_none()
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn task_cancel_honors_reason_validation_and_client_request_id() {
        let (dir, host, parent_id, caller) = make_host();
        let child_id = make_child(&host, &dir, &parent_id, "Cancel Child", None);

        // Blank reason is rejected.
        let SurfaceResult::Error { error } = host
            .task_cancel(
                &caller,
                TaskCancelArgs {
                    task_id: child_id.clone(),
                    reason: Some("   ".into()),
                    client_request_id: Some("cancel-blank".into()),
                    host: None,
                },
            )
            .await
        else {
            panic!("blank reason must fail");
        };
        assert_eq!(error.code, ErrorCode::InvalidRequest);

        // Valid cancel with clientRequestId replays identically and rejects mismatched args.
        let first = host
            .task_cancel(
                &caller,
                TaskCancelArgs {
                    task_id: child_id.clone(),
                    reason: Some("Superseded".into()),
                    client_request_id: Some("cancel-key-1".into()),
                    host: None,
                },
            )
            .await;
        assert!(first.is_ok(), "{first:?}");
        let replay = host
            .task_cancel(
                &caller,
                TaskCancelArgs {
                    task_id: child_id.clone(),
                    reason: Some("Superseded".into()),
                    client_request_id: Some("cancel-key-1".into()),
                    host: None,
                },
            )
            .await;
        assert_eq!(first, replay);

        let SurfaceResult::Error { error } = host
            .task_cancel(
                &caller,
                TaskCancelArgs {
                    task_id: child_id.clone(),
                    reason: Some("Different reason".into()),
                    client_request_id: Some("cancel-key-1".into()),
                    host: None,
                },
            )
            .await
        else {
            panic!("mismatched clientRequestId on task_cancel must conflict");
        };
        assert_eq!(error.code, ErrorCode::Conflict);
        assert_eq!(error.reason, "idempotency_mismatch");

        host.shutdown().await;
    }

    #[tokio::test]
    async fn task_create_exposes_child_task_identity() {
        let (_dir, host, _parent_id, caller) = make_host();
        let args: crate::api::TaskCreateArgs = serde_json::from_value(json!({
            "task": "Inspect the bounded task", "title": "Task identity", "clientRequestId": "task-shape"
        })).unwrap();
        let SurfaceResult::Ok { value, .. } = host.task_create(&caller, args).await else {
            panic!("task.create failed")
        };
        let task_id = value["taskId"].as_str().expect("taskId");
        assert_eq!(value["childThreadId"], task_id);
        assert_eq!(value["started"]["childThreadId"], task_id);
        assert_eq!(value["link"], value["started"]["link"]);
        assert!(matches!(
            host.task_read(
                &caller,
                TaskReadArgs {
                    task_id: ThreadId::new(task_id),
                    host: None
                }
            )
            .await,
            SurfaceResult::Ok { .. }
        ));
        host.shutdown().await;
    }

    #[tokio::test]
    async fn task_read_and_task_cancel_operate_on_child_task() {
        let (dir, host, parent_id, caller) = make_host();
        let child_id = make_child(&host, &dir, &parent_id, "Bounded Task", None);
        host.runtime_update(&child_id, |rt| {
            rt.report = Some((ReportOutcome::Succeeded, "All checks green".into()));
        });

        let SurfaceResult::Ok {
            value: read_val, ..
        } = host
            .task_read(
                &caller,
                TaskReadArgs {
                    task_id: child_id.clone(),
                    host: None,
                },
            )
            .await
        else {
            panic!("task_read failed");
        };
        assert_eq!(read_val["taskId"], child_id.as_str());
        assert_eq!(read_val["threadId"], child_id.as_str());
        assert_eq!(read_val["card"]["threadId"], child_id.as_str());
        assert_eq!(read_val["result"]["outcome"], "succeeded");
        assert_eq!(read_val["result"]["summary"], "All checks green");

        let SurfaceResult::Ok {
            value: cancel_val, ..
        } = host
            .task_cancel(
                &caller,
                TaskCancelArgs {
                    task_id: child_id.clone(),
                    reason: Some("No longer needed".into()),
                    client_request_id: Some("cancel-1".into()),
                    host: None,
                },
            )
            .await
        else {
            panic!("task_cancel failed");
        };
        assert_eq!(cancel_val["taskId"], child_id.as_str());
        assert_eq!(cancel_val["cancelled"], false);
        assert_eq!(cancel_val["status"], "not_running");
        assert_eq!(cancel_val["reason"], "No longer needed");

        host.shutdown().await;
    }

    #[tokio::test]
    async fn task_cancel_cancels_slot_waiting_task_and_prevents_it_from_starting() {
        use crate::api::WsHost;
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
        let mut opts = HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "ui-token".into(),
            dir.path().display().to_string(),
        );
        opts.max_runs = Some(1);
        let fake = Arc::new(FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        }));
        let stall = StallRecorder::open(dir.path()).unwrap();
        let host = Host::open(opts, store, fake.clone(), stall).unwrap();
        host.start(&[]).await.unwrap();

        let parent = create_thread(
            &host,
            None,
            NewThread {
                project_id: Some(ProjectId::new("proj-alpha")),
                kind: ThreadKind::User,
                side_chat_of: None,
                title: "Parent".into(),
                bot_id: None,
                parent: None,
                launched_by: None,
                engine: EngineConfig {
                    interaction_mode: None,
                    provider_instance_id: "codex".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "gpt-5.3-codex".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::Auto,
                    cwd: dir.path().display().to_string(),
                },
                bot_work_kind: None,
            },
        )
        .unwrap();
        let parent_run = RunId::new("run_parent_slot_test");
        host.runtime_update(&parent.id, |rt| {
            rt.kind = Some(ThreadKind::User);
            rt.active_run = Some(parent_run.clone());
            rt.session_alive = true;
            rt.process_generation = 1;
        });
        let caller = Caller {
            process_generation: 1,
            thread_id: parent.id.clone(),
            run_id: parent_run,
            kind: ThreadKind::User,
        };

        // Occupy the single concurrency slot with child A.
        let child_a = make_child(&host, &dir, &parent.id, "Slot Holder", None);
        let child_b = make_child(&host, &dir, &parent.id, "Queued Before Slot", None);

        host.command(goat2_contracts::ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r-a".into(),
            client_request_id: "in-slot-a".into(),
            thread_id: child_a.clone(),
            text: "hold the only run slot".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            model_override: None,
        })
        .await
        .unwrap();
        let start = std::time::Instant::now();
        while fake.active_turn(&child_a).is_none() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "child A did not start"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Start child B while the single run slot is busy -> child B waits in WaitingPermit.
        host.command(goat2_contracts::ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r-b".into(),
            client_request_id: "in-slot-b".into(),
            thread_id: child_b.clone(),
            text: "must be cancelled before getting a slot".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            model_override: None,
        })
        .await
        .unwrap();
        let wait_start = std::time::Instant::now();
        while !host.runtime_of(&child_b).is_some_and(|rt| rt.busy) {
            assert!(
                wait_start.elapsed() < Duration::from_secs(5),
                "child B did not enter waiting state"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(fake.active_turn(&child_b).is_none());

        // Cancel child B before it gets a slot.
        let SurfaceResult::Ok {
            value: cancel_val, ..
        } = host
            .task_cancel(
                &caller,
                TaskCancelArgs {
                    task_id: child_b.clone(),
                    reason: Some("Slot no longer needed".into()),
                    client_request_id: Some("cancel-slot-wait-b".into()),
                    host: None,
                },
            )
            .await
        else {
            panic!("task_cancel on slot-waiting child must succeed");
        };
        assert_eq!(cancel_val["cancelled"], true);
        assert_eq!(cancel_val["status"], "cancelled_before_start");
        assert!(cancel_val["stoppedRunId"].is_null());

        // Release child A's slot and verify child B NEVER starts.
        assert!(fake.finish_turn(&child_a, "done"));
        let done_start = std::time::Instant::now();
        while host.runtime_of(&child_a).is_some_and(|rt| rt.busy) {
            assert!(
                done_start.elapsed() < Duration::from_secs(5),
                "child A did not finish"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            fake.turn_texts(&child_b).is_empty(),
            "cancelled slot-waiting child B must never start after slot frees"
        );
        assert_eq!(
            host.store().card(&child_b).unwrap().status,
            goat2_contracts::ThreadStatus::Queued,
            "cancelled slot-waiting child B stays held as Queued rather than Running"
        );
        assert!(
            host.is_queue_held(&child_b),
            "cancelled slot-waiting child B queue must stay held"
        );
        assert!(
            host.runtime_of(&child_b)
                .and_then(|rt| rt.active_run)
                .is_none(),
            "cancelled child B must have no active run"
        );

        host.shutdown().await;
    }

    #[tokio::test]
    async fn thread_search_returns_matching_threads_and_rejects_blank_query() {
        let (dir, host, _parent_id, caller) = make_host();
        let match_id = make_top_level(
            &host,
            &dir,
            "Deploy Kubernetes cluster",
            Some(ProjectId::new("proj-infra")),
        );
        let _other_id = make_top_level(
            &host,
            &dir,
            "Refactor CSS layout",
            Some(ProjectId::new("proj-web")),
        );

        let SurfaceResult::Error { error } = host
            .thread_search(
                &caller,
                ThreadSearchArgs {
                    query: "   ".into(),
                    ..Default::default()
                },
            )
            .await
        else {
            panic!("blank query should fail");
        };
        assert_eq!(error.code, ErrorCode::InvalidRequest);

        // Default search stays scoped to caller's project (parent has proj-alpha, not proj-infra).
        let SurfaceResult::Ok {
            value: scoped_default,
            ..
        } = host
            .thread_search(
                &caller,
                ThreadSearchArgs {
                    query: "kubernetes".into(),
                    limit: Some(10),
                    ..Default::default()
                },
            )
            .await
        else {
            panic!("default scoped thread_search failed");
        };
        assert_eq!(scoped_default["total"], 0);

        // Explicit allProjects: true searches across all projects.
        let SurfaceResult::Ok {
            value: all_proj_res,
            ..
        } = host
            .thread_search(
                &caller,
                ThreadSearchArgs {
                    query: "kubernetes".into(),
                    all_projects: Some(true),
                    limit: Some(10),
                    ..Default::default()
                },
            )
            .await
        else {
            panic!("allProjects thread_search failed");
        };
        assert_eq!(all_proj_res["total"], 1);

        let SurfaceResult::Ok { value, .. } = host
            .thread_search(
                &caller,
                ThreadSearchArgs {
                    query: "kubernetes".into(),
                    project_id: Some(ProjectId::new("proj-infra")),
                    limit: Some(10),
                    ..Default::default()
                },
            )
            .await
        else {
            panic!("thread_search failed");
        };
        assert_eq!(value["total"], 1);
        assert_eq!(value["hits"][0]["threadId"], match_id.as_str());
        assert_eq!(value["threads"][0]["threadId"], match_id.as_str());

        host.shutdown().await;
    }

    #[tokio::test]
    async fn thread_unwatch_returns_honest_not_supported() {
        let (dir, host, parent_id, caller) = make_host();
        let child_id = make_child(&host, &dir, &parent_id, "Watched Child", None);

        for target in [&parent_id, &child_id] {
            let SurfaceResult::Error { error } = host
                .thread_unwatch(
                    &caller,
                    ThreadUnwatchArgs {
                        thread_id: target.clone(),
                        host: None,
                    },
                )
                .await
            else {
                panic!("thread_unwatch must honestly return Unavailable/not_supported");
            };
            assert_eq!(error.code, ErrorCode::Unavailable);
            assert_eq!(error.reason, "not_supported");
        }

        host.shutdown().await;
    }

    #[tokio::test]
    async fn mcp_host_diagnostics_rejects_out_of_range_args_without_silent_clamp() {
        let (_dir, host, _parent_id, caller) = make_host();

        for invalid_limit in [
            0usize,
            crate::diagnostics::DEFAULT_RING_CAPACITY + 1,
            10_000,
        ] {
            let SurfaceResult::Error { error } = host
                .mcp_host_diagnostics(
                    &caller,
                    crate::api::HostDiagnosticsArgs {
                        log_limit: Some(invalid_limit),
                        ..Default::default()
                    },
                )
                .await
            else {
                panic!("logLimit={invalid_limit} must be rejected instead of silently clamped");
            };
            assert_eq!(error.code, ErrorCode::InvalidRequest);
            assert_eq!(error.reason, "invalid_params");
        }

        let SurfaceResult::Error { error } = host
            .mcp_host_diagnostics(
                &caller,
                crate::api::HostDiagnosticsArgs {
                    log_category: Some("   ".to_owned()),
                    ..Default::default()
                },
            )
            .await
        else {
            panic!("blank logCategory must be rejected");
        };
        assert_eq!(error.code, ErrorCode::InvalidRequest);
        assert_eq!(error.reason, "invalid_params");

        // Boundary values 1 and DEFAULT_RING_CAPACITY remain accepted.
        for valid_limit in [1usize, crate::diagnostics::DEFAULT_RING_CAPACITY] {
            let res = host
                .mcp_host_diagnostics(
                    &caller,
                    crate::api::HostDiagnosticsArgs {
                        log_limit: Some(valid_limit),
                        ..Default::default()
                    },
                )
                .await;
            assert!(
                matches!(res, SurfaceResult::Ok { .. }),
                "logLimit={valid_limit} should succeed, got {res:?}"
            );
        }

        host.shutdown().await;
    }

    #[test]
    fn core_extra_catalog_entries_parse_and_match_struct_schemas() {
        let entries: Vec<serde_json::Value> = serde_json::from_str(
            goat2_host_mcp_catalog::SOURCES
                .iter()
                .find(|s| s.name == "catalog/core_extra.json")
                .expect("core_extra.json source")
                .json,
        )
        .expect("core_extra.json must be valid JSON array");
        assert_eq!(entries.len(), 5);

        fn check_fields<T: serde::de::DeserializeOwned + serde::Serialize>(e: &serde_json::Value) {
            let decoded: T = serde_json::from_value(e["examples"][0]["args"].clone())
                .unwrap_or_else(|err| panic!("{} example decode failed: {err}", e["path"]));
            let serialized = serde_json::to_value(decoded).unwrap();
            let actual: BTreeSet<_> = serialized.as_object().unwrap().keys().cloned().collect();
            let expected: BTreeSet<_> = e["inputSchema"]["properties"]
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect();
            assert_eq!(actual, expected, "{}", e["path"]);
            let desc = e["description"].as_str().unwrap();
            assert!(
                desc.encode_utf16().count() <= 400,
                "{}: description too long",
                e["path"]
            );
        }

        for e in &entries {
            match e["path"].as_str().unwrap() {
                "decision.request" => check_fields::<DecisionRequestArgs>(e),
                "task.read" => check_fields::<TaskReadArgs>(e),
                "task.cancel" => check_fields::<TaskCancelArgs>(e),
                "thread.search" => check_fields::<ThreadSearchArgs>(e),
                "thread.unwatch" => check_fields::<ThreadUnwatchArgs>(e),
                other => panic!("unexpected path in core_extra.json: {other}"),
            }
        }
    }

    fn make_thread_with_details(
        host: &Host,
        dir: &tempfile::TempDir,
        kind: ThreadKind,
        title: &str,
        project_id: Option<ProjectId>,
        branch: Option<&str>,
        answer_text: Option<&str>,
    ) -> ThreadId {
        let is_bot = kind == ThreadKind::Bot;
        let card = create_thread(
            host,
            None,
            NewThread {
                project_id,
                kind,
                side_chat_of: None,
                title: title.into(),
                bot_id: is_bot.then(|| goat2_contracts::BotId::new("bot-1")),
                parent: None,
                launched_by: None,
                engine: EngineConfig {
                    interaction_mode: None,
                    provider_instance_id: "codex".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "gpt-5.3-codex".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::Auto,
                    cwd: dir.path().display().to_string(),
                },
                bot_work_kind: None,
            },
        )
        .unwrap();
        if let Some(branch_name) = branch {
            let ws = goat2_contracts::ThreadWorkspace {
                mode: goat2_contracts::ThreadEnvMode::Worktree,
                root: dir.path().display().to_string(),
                worktree_path: Some(dir.path().display().to_string()),
                branch: Some(branch_name.into()),
                base_ref: Some("goat2".into()),
                managed: true,
                preparation: None,
                note: None,
                repository: None,
                same_repository: None,
            };
            host.store()
                .append(
                    &card.id,
                    vec![LogEvent::ThreadChanged(Box::new(
                        goat2_contracts::ThreadChanged {
                            workspace: Some(Some(ws)),
                            ..Default::default()
                        },
                    ))],
                )
                .unwrap();
        }
        if let Some(answer) = answer_text {
            host.store()
                .append(
                    &card.id,
                    vec![LogEvent::UserNotified(UserNotified {
                        stall: None,
                        run_id: None,
                        kind: NotifyKind::Ack,
                        text: answer.into(),
                        source: None,
                    })],
                )
                .unwrap();
        }
        card.id
    }

    #[tokio::test]
    async fn thread_list_emits_explicit_scope_counts_hint_and_bot_unbound_defaults() {
        let (dir, host, _parent_id, repo_user_caller) = make_host();

        // Populate threads across multiple projects.
        let alpha_1 = make_thread_with_details(
            &host,
            &dir,
            ThreadKind::User,
            "Alpha Build Fix",
            Some(ProjectId::new("proj-alpha")),
            Some("feat/alpha-fix"),
            Some(&format!(
                "First line summary: {}\nSecond line ignored",
                "a".repeat(220)
            )),
        );
        let beta_1 = make_thread_with_details(
            &host,
            &dir,
            ThreadKind::User,
            "Beta Deploy",
            Some(ProjectId::new("proj-beta")),
            Some("feat/beta"),
            Some("Deployed cleanly."),
        );
        let gamma_1 = make_thread_with_details(
            &host,
            &dir,
            ThreadKind::User,
            "Gamma Audit",
            Some(ProjectId::new("proj-gamma")),
            None,
            None,
        );

        // 1. Repo-bound user thread calling thread.list({}) stays launched_by_self,
        //    reports total=0, totalAllProjects>0, and gives a clear 1-line hint!
        let SurfaceResult::Ok {
            value: repo_default,
            ..
        } = host
            .thread_list(&repo_user_caller, ThreadListArgs::default())
            .await
        else {
            panic!("repo default thread_list failed");
        };
        assert_eq!(repo_default["scope"], "launched_by_self");
        assert_eq!(repo_default["detail"], "summary");
        assert_eq!(repo_default["total"], 0);
        assert_eq!(repo_default["returned"], 0);
        assert!(repo_default["totalAllProjects"].as_u64().unwrap() >= 4);
        let hint = repo_default["hint"].as_str().expect("hint must be present");
        assert!(hint.contains("allProjects: true"), "{hint}");

        // 2. Repo-bound user thread passing explicit empty projectId gets scope="project" + hint.
        let SurfaceResult::Ok {
            value: empty_proj, ..
        } = host
            .thread_list(
                &repo_user_caller,
                serde_json::from_value(json!({ "projectId": "proj-empty" })).unwrap(),
            )
            .await
        else {
            panic!("empty projectId thread_list failed");
        };
        assert_eq!(empty_proj["scope"], "project");
        assert_eq!(empty_proj["total"], 0);
        assert!(empty_proj["totalAllProjects"].as_u64().unwrap() >= 4);
        let proj_hint = empty_proj["hint"]
            .as_str()
            .expect("project hint must be present");
        assert!(proj_hint.contains("allProjects: true"), "{proj_hint}");

        // 3. Partial project scope (0 < total < totalAllProjects) also includes hint.
        let SurfaceResult::Ok {
            value: beta_only, ..
        } = host
            .thread_list(
                &repo_user_caller,
                serde_json::from_value(json!({ "projectId": "proj-beta" })).unwrap(),
            )
            .await
        else {
            panic!("beta projectId thread_list failed");
        };
        assert_eq!(beta_only["scope"], "project");
        assert_eq!(beta_only["total"], 1);
        assert!(beta_only["totalAllProjects"].as_u64().unwrap() > 1);
        assert!(
            beta_only["hint"]
                .as_str()
                .unwrap()
                .contains("allProjects: true")
        );

        // 4. Bot thread (even when bound to its own project!) defaults to allProjects: true.
        let bot_id = make_thread_with_details(
            &host,
            &dir,
            ThreadKind::Bot,
            "GOAT Assistant Bot",
            Some(ProjectId::new("proj-bot-home")),
            None,
            None,
        );
        let bot_caller = Caller {
            process_generation: 1,
            thread_id: bot_id.clone(),
            run_id: RunId::new("run_bot_1"),
            kind: ThreadKind::Bot,
        };
        register_bot_fixture(&host, &bot_id);
        let SurfaceResult::Ok {
            value: bot_default, ..
        } = host
            .thread_list(
                &bot_caller,
                serde_json::from_value(json!({ "includeFinished": true })).unwrap(),
            )
            .await
        else {
            panic!("bot default thread_list failed");
        };
        assert_eq!(bot_default["scope"], "all_projects");
        assert!(bot_default.get("hint").is_none(), "{bot_default}");
        assert_eq!(bot_default["total"], bot_default["totalAllProjects"]);
        let bot_ids: BTreeSet<&str> = bot_default["threads"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["threadId"].as_str().unwrap())
            .collect();
        assert!(bot_ids.contains(alpha_1.as_str()));
        assert!(bot_ids.contains(beta_1.as_str()));
        assert!(bot_ids.contains(gamma_1.as_str()));

        // Verify compact summary fields on alpha_1 (foldState, model, branch, lastAnsweredLine <= 160 chars).
        let alpha_row = bot_default["threads"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["threadId"] == alpha_1.as_str())
            .expect("alpha_1 row present");
        assert_eq!(alpha_row["projectId"], "proj-alpha");
        assert_eq!(alpha_row["foldState"], "finished");
        assert_eq!(alpha_row["model"], "gpt-5.3-codex");
        assert_eq!(alpha_row["branch"], "feat/alpha-fix");
        let answer_line = alpha_row["lastAnsweredLine"].as_str().unwrap();
        assert!(
            answer_line.chars().count() <= 160,
            "lastAnsweredLine exceeded 160 chars: {}",
            answer_line.chars().count()
        );
        assert!(!answer_line.contains('\n'));
        assert!(
            alpha_row.get("link").is_none(),
            "summary omits verbose link"
        );

        // 5. Bot can explicitly narrow with allProjects: false or projectId.
        let SurfaceResult::Ok {
            value: bot_narrow, ..
        } = host
            .thread_list(
                &bot_caller,
                serde_json::from_value(json!({ "allProjects": false })).unwrap(),
            )
            .await
        else {
            panic!("bot allProjects:false failed");
        };
        assert_eq!(bot_narrow["scope"], "project");
        assert_eq!(bot_narrow["total"], 1);
        assert!(bot_narrow["hint"].is_string());

        // 6. Unbound/scratch user thread (project_id: None) defaults to all_projects.
        let scratch_id = make_thread_with_details(
            &host,
            &dir,
            ThreadKind::User,
            "Scratch Session",
            None,
            None,
            None,
        );
        let scratch_caller = Caller {
            process_generation: 1,
            thread_id: scratch_id,
            run_id: RunId::new("run_scratch_1"),
            kind: ThreadKind::User,
        };
        let SurfaceResult::Ok {
            value: scratch_list,
            ..
        } = host
            .thread_list(&scratch_caller, ThreadListArgs::default())
            .await
        else {
            panic!("scratch default thread_list failed");
        };
        assert_eq!(scratch_list["scope"], "all_projects");
        assert!(scratch_list["total"].as_u64().unwrap() >= 5);

        // 7. Singular `status` filter and `detail: "full"` work; contradictory projectId + allProjects errors.
        let SurfaceResult::Ok {
            value: full_idle, ..
        } = host
            .thread_list(
                &bot_caller,
                serde_json::from_value(json!({
                    "allProjects": true,
                    "status": "idle",
                    "detail": "full",
                    "limit": 5
                }))
                .unwrap(),
            )
            .await
        else {
            panic!("status + full detail failed");
        };
        assert_eq!(full_idle["detail"], "full");
        assert!(full_idle["threads"][0]["link"].is_string());

        let conflict = host
            .thread_list(
                &bot_caller,
                serde_json::from_value(json!({
                    "projectId": "proj-alpha",
                    "allProjects": true
                }))
                .unwrap(),
            )
            .await;
        assert!(matches!(
            conflict,
            SurfaceResult::Error { ref error } if error.code == ErrorCode::InvalidRequest
        ));

        host.shutdown().await;
    }

    #[tokio::test]
    async fn thread_list_budget_packing_stays_under_8kib_and_paginates_all_65_threads() {
        let (dir, host, _parent_id, caller) = make_host();
        let mut expected_ids = BTreeSet::new();
        expected_ids.insert(caller.thread_id.as_str().to_owned());

        for i in 0..64 {
            let proj = format!("proj-{}", i % 5);
            let title =
                format!("Investigation thread #{i:02} — diagnosing distributed MCP sync latency");
            let branch = format!("goat2_lane_{i:02}_pagination_verification");
            let answer = format!(
                "Completed verification pass #{i:02}: {}",
                "detailed-finding-".repeat(20)
            );
            let id = make_thread_with_details(
                &host,
                &dir,
                ThreadKind::User,
                &title,
                Some(ProjectId::new(proj)),
                Some(&branch),
                Some(&answer),
            );
            expected_ids.insert(id.as_str().to_owned());
        }
        assert_eq!(expected_ids.len(), 65);

        for detail in ["summary", "full"] {
            let mut visited = Vec::new();
            let mut cursor: Option<String> = None;
            let mut saw_budget_truncation = false;
            let mut pages = 0usize;

            loop {
                pages += 1;
                assert!(
                    pages <= 65,
                    "pagination loop exceeded thread count for {detail}"
                );
                let args: ThreadListArgs = serde_json::from_value(json!({
                    "allProjects": true,
                    "includeFinished": true,
                    "detail": detail,
                    "limit": 50,
                    "cursor": cursor,
                }))
                .unwrap();
                let res = host.thread_list(&caller, args).await;
                let wrapped = crate::mcp::outbound::tool_result_with_cap(res, 8 * 1024).unwrap();
                assert_eq!(wrapped.is_error, Some(false));
                let content = serde_json::to_value(&wrapped.content).unwrap();
                let text = content[0]["text"].as_str().unwrap();
                assert!(
                    text.len() < 8 * 1024,
                    "{detail} page {pages} exceeded 8192 bytes: {}",
                    text.len()
                );
                let parsed: serde_json::Value =
                    serde_json::from_str(text).expect("valid JSON under 8 KiB");
                assert_eq!(parsed["status"], "ok", "{parsed}");
                assert!(
                    parsed.get("preview").is_none(),
                    "{detail} page {pages} must not fall back to outbound preview truncation: {parsed}"
                );
                let val = &parsed["value"];
                assert_eq!(val["scope"], "all_projects");
                assert_eq!(val["detail"], detail);
                assert_eq!(val["total"], 65);
                assert_eq!(val["totalAllProjects"], 65);
                let rows = val["threads"].as_array().unwrap();
                assert!(!rows.is_empty());
                assert_eq!(val["returned"].as_u64().unwrap() as usize, rows.len());
                if val["truncatedByBudget"] == true {
                    saw_budget_truncation = true;
                }
                for row in rows {
                    visited.push(row["threadId"].as_str().unwrap().to_owned());
                }
                if val["hasMore"] == false {
                    assert!(val["nextCursor"].is_null());
                    break;
                }
                cursor = Some(val["nextCursor"].as_str().expect("nextCursor").to_owned());
            }

            assert!(
                saw_budget_truncation,
                "{detail} mode with limit=50 over 65 threads should exercise budget packing"
            );
            let unique: BTreeSet<String> = visited.iter().cloned().collect();
            assert_eq!(
                visited.len(),
                unique.len(),
                "{detail} pagination returned duplicates"
            );
            assert_eq!(
                unique, expected_ids,
                "{detail} pagination missed or added threads"
            );
        }

        host.shutdown().await;
    }

    #[tokio::test]
    async fn thread_search_bot_default_and_budget_pagination_under_8kib() {
        let (dir, host, _parent_id, _repo_caller) = make_host();
        let bot_id = make_thread_with_details(
            &host,
            &dir,
            ThreadKind::Bot,
            "Bot coordinator",
            Some(ProjectId::new("proj-bot")),
            None,
            None,
        );
        register_bot_fixture(&host, &bot_id);
        let bot_caller = Caller {
            process_generation: 1,
            thread_id: bot_id,
            run_id: RunId::new("run_bot_search"),
            kind: ThreadKind::Bot,
        };

        let mut expected_ids = BTreeSet::new();
        for i in 0..36 {
            let proj = format!("proj-search-{}", i % 4);
            let title = format!(
                "Pagination target #{i:02} — verifying clean cursor boundaries across projects"
            );
            let id = make_thread_with_details(
                &host,
                &dir,
                ThreadKind::User,
                &title,
                Some(ProjectId::new(proj)),
                Some("feat/search-budget"),
                Some(&"search-answer-content-".repeat(15)),
            );
            expected_ids.insert(id.as_str().to_owned());
        }

        // Bot searching WITHOUT allProjects defaults to all_projects and paginates strictly < 8 KiB!
        let mut visited = Vec::new();
        let mut cursor: Option<String> = None;
        let mut saw_budget_truncation = false;
        let mut pages = 0usize;
        loop {
            pages += 1;
            assert!(pages <= 40);
            let res = host
                .thread_search(
                    &bot_caller,
                    ThreadSearchArgs {
                        query: "Pagination target".into(),
                        limit: Some(50),
                        cursor: cursor.clone(),
                        ..Default::default()
                    },
                )
                .await;
            let wrapped = crate::mcp::outbound::tool_result_with_cap(res, 8 * 1024).unwrap();
            assert_eq!(wrapped.is_error, Some(false));
            let content = serde_json::to_value(&wrapped.content).unwrap();
            let text = content[0]["text"].as_str().unwrap();
            assert!(
                text.len() < 8 * 1024,
                "thread.search page {pages} exceeded 8192 bytes: {}",
                text.len()
            );
            let parsed: serde_json::Value = serde_json::from_str(text).unwrap();
            assert_eq!(parsed["status"], "ok");
            assert!(parsed.get("preview").is_none());
            let val = &parsed["value"];
            assert_eq!(val["scope"], "all_projects");
            assert_eq!(val["detail"], "summary");
            assert_eq!(val["total"], 36);
            let hits = val["hits"].as_array().unwrap();
            assert!(!hits.is_empty());
            assert_eq!(val["returned"].as_u64().unwrap() as usize, hits.len());
            if val["truncatedByBudget"] == true {
                saw_budget_truncation = true;
            }
            for hit in hits {
                visited.push(hit["threadId"].as_str().unwrap().to_owned());
            }
            if val["hasMore"] == false {
                assert!(val["nextCursor"].is_null());
                break;
            }
            cursor = Some(val["nextCursor"].as_str().unwrap().to_owned());
        }

        assert!(saw_budget_truncation);
        let unique: BTreeSet<String> = visited.iter().cloned().collect();
        assert_eq!(visited.len(), unique.len(), "duplicate search hits");
        assert_eq!(unique, expected_ids, "missing search hits");

        host.shutdown().await;
    }

    #[tokio::test]
    async fn outside_client_send_organize_and_interrupt_serialize_with_target_mode_raise() {
        use crate::core::actor::{Msg, NewInput};
        use goat2_contracts::InputSource;

        let (_dir, host, _parent_id, _parent_caller) = make_host();
        let cwd = std::env::temp_dir().display().to_string();
        let target = create_thread(
            &host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::User,
                side_chat_of: None,
                title: "Target Thread".into(),
                bot_id: None,
                parent: None,
                launched_by: None,
                engine: EngineConfig {
                    interaction_mode: None,
                    provider_instance_id: "codex".into(),
                    model_selection: goat2_contracts::ModelSelection {
                        instance_id: "codex".into(),
                        model: "gpt-test".into(),
                        options: None,
                    },
                    runtime_mode: goat2_contracts::RuntimeMode::ApprovalRequired,
                    cwd,
                },
                bot_work_kind: None,
            },
        )
        .expect("create target thread");

        let ceiling = goat2_contracts::RuntimeMode::ApprovalRequired;
        let selection = target.engine.model_selection.clone();

        // Queue a SwitchProvider raising runtime_mode to FullAccess directly ahead of
        // InputWithCeiling, OrganizeWithCeiling, and InterruptWithCeiling on the SAME target
        // actor mailbox so the actor processes them back-to-back with zero sleep.
        let (sw_tx, sw_rx) = tokio::sync::oneshot::channel();
        let (in_tx, in_rx) = tokio::sync::oneshot::channel();
        let (org_tx, org_rx) = tokio::sync::oneshot::channel();
        let (int_tx, int_rx) = tokio::sync::oneshot::channel();

        assert!(host.send(
            &target.id,
            Msg::SwitchProvider {
                selection,
                defer_if_busy: false,
                runtime_mode: Some(goat2_contracts::RuntimeMode::FullAccess),
                follow_up_mode: None,
                reply: sw_tx,
            },
        ));
        assert!(host.send(
            &target.id,
            Msg::InputWithCeiling(
                NewInput {
                    context_records: Vec::new(),
                    caller_run: None,
                    from: InputSource::System,
                    created_by: Some(goat2_contracts::Actor::Agent),
                    sender_thread_id: None,
                    creation_source: Some(goat2_contracts::CreationSource::Mcp),
                    kind: None,
                    source: None,
                    request_hash: None,
                    target_boundary: None,
                    text: "should be refused after mode raise".into(),
                    attachments: Vec::new(),
                    mode: None,
                    client_request_id: "race-send-1".into(),
                    model_override: None,
                },
                ceiling.clone(),
                in_tx,
            ),
        ));
        assert!(host.send(
            &target.id,
            Msg::OrganizeWithCeiling(
                crate::thread_actions::OrganizeOp::Settle {
                    settled_at: None,
                    expected_latest_run_id: None,
                },
                ceiling.clone(),
                org_tx,
            ),
        ));
        assert!(host.send(
            &target.id,
            Msg::InterruptWithCeiling {
                run_id: None,
                hold: false,
                reason: Some("race interrupt".into()),
                stopped_by: None,
                ceiling: ceiling.clone(),
                reply: int_tx,
            },
        ));

        sw_rx.await.unwrap().expect("switch raised mode");
        let send_err = in_rx.await.unwrap().expect_err("input must be refused");
        assert_eq!(
            send_err.code,
            crate::api::Reason::RuntimeModeEscalationDenied
        );
        let org_err = org_rx.await.unwrap().expect_err("organize must be refused");
        assert_eq!(
            org_err.code,
            crate::api::Reason::RuntimeModeEscalationDenied
        );
        let int_err = int_rx
            .await
            .unwrap()
            .expect_err("interrupt must be refused");
        assert_eq!(
            int_err.code,
            crate::api::Reason::RuntimeModeEscalationDenied
        );

        // Pin/Archive atomic write-lock path also refuses after mode raise.
        let pin_res = host.apply_outside_client_organize(
            &target.id,
            goat2_contracts::ThreadOrganizeInput::Pin {
                thread_id: Some(target.id.clone()),
                client_request_id: None,
                host: None,
            },
            &ceiling,
        );
        match pin_res {
            SurfaceResult::Error { error } => {
                assert_eq!(error.code, ErrorCode::PermissionDenied);
                assert_eq!(error.reason, "runtime_mode_escalation_denied");
            }
            other => panic!("expected runtime_mode_escalation_denied, got {other:?}"),
        }

        // Verify zero InputAccepted or pin/settle events landed in the target thread log.
        let lines = host.inner.store.read_after(&target.id, 0).unwrap();
        assert!(
            !lines
                .iter()
                .any(|l| matches!(l.event, LogEvent::InputAccepted(_))),
            "no input may be admitted after runtime mode raise"
        );
        let final_card = host.inner.store.card(&target.id).unwrap();
        assert_eq!(
            final_card.engine.runtime_mode,
            goat2_contracts::RuntimeMode::FullAccess
        );
        assert!(final_card.pinned_at.is_none());
        assert!(final_card.settled_at.is_none());

        host.shutdown().await;
    }

    #[tokio::test]
    async fn outside_client_interrupt_serializes_with_change_thread_and_fence_await() {
        use crate::api::WsHost;
        use crate::core::actor::{Msg, NewInput};
        use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};
        use goat2_contracts::{InputSource, RuntimeMode};

        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ThreadStore> =
            Arc::new(LaneAStore::open(dir.path()).expect("open store").0);
        let opts = HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "ui-token".into(),
            dir.path().display().to_string(),
        );
        let fake = Arc::new(FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        }));
        let stall = StallRecorder::open(dir.path()).unwrap();
        let host = Host::open(opts, store, fake.clone(), stall).unwrap();

        let make_running_thread = |title: &str| {
            create_thread(
                &host,
                None,
                NewThread {
                    project_id: None,
                    kind: ThreadKind::User,
                    side_chat_of: None,
                    title: title.into(),
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    engine: EngineConfig {
                        interaction_mode: None,
                        provider_instance_id: "codex".into(),
                        model_selection: goat2_contracts::ModelSelection {
                            instance_id: "codex".into(),
                            model: "gpt-test".into(),
                            options: None,
                        },
                        runtime_mode: RuntimeMode::ApprovalRequired,
                        cwd: dir.path().display().to_string(),
                    },
                    bot_work_kind: None,
                },
            )
            .expect("create target thread")
        };

        let start_run = |tid: ThreadId, req_id: &str| {
            let h = host.clone();
            let req = req_id.to_owned();
            async move {
                let (tx, rx) = tokio::sync::oneshot::channel();
                assert!(h.send(
                    &tid,
                    Msg::Input(
                        NewInput {
                            context_records: Vec::new(),
                            caller_run: None,
                            from: InputSource::User,
                            created_by: None,
                            sender_thread_id: None,
                            creation_source: None,
                            kind: None,
                            source: None,
                            request_hash: None,
                            target_boundary: None,
                            text: "start active turn".into(),
                            attachments: Vec::new(),
                            mode: None,
                            client_request_id: req,
                            model_override: None,
                        },
                        tx,
                    ),
                ));
                rx.await.unwrap().expect("input accepted");
                tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    loop {
                        if h.runtime_of(&tid).is_some_and(|rt| rt.active_run.is_some()) {
                            break;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                    }
                })
                .await
                .expect("turn became active");
            }
        };

        // 1. Direct `Command::ChangeThread` raising runtime_mode to FullAccess serializes through
        //    the target thread actor (`Msg::ChangeThread`), so an outside-client interrupt with
        //    ApprovalRequired ceiling is refused and leaves the active run untouched.
        let t_cmd = make_running_thread("ChangeThread Interrupt Target");
        start_run(t_cmd.id.clone(), "int-race-cmd-start").await;

        let change_cmd: crate::api::Command = serde_json::from_value(serde_json::json!({
            "type": "change_thread",
            "reqId": "req-raise",
            "clientRequestId": "raise-mode-cmd-1",
            "threadId": t_cmd.id,
            "runtimeMode": "full-access"
        }))
        .unwrap();
        host.command(change_cmd)
            .await
            .expect("change_thread raised mode");

        let err = host
            .interrupt_thread_with_ceiling(
                crate::api::InterruptArgs {
                    thread_id: t_cmd.id.clone(),
                    run_id: None,
                    reason: Some("should be refused after ChangeThread".into()),
                    stop_cascade: false,
                    stopped_by: None,
                    client_request_id: None,
                },
                false,
                RuntimeMode::ApprovalRequired,
            )
            .await
            .expect_err("interrupt must be refused after ChangeThread mode raise");
        assert_eq!(err.code, crate::api::Reason::RuntimeModeEscalationDenied);
        assert!(!host.runtime_of(&t_cmd.id).unwrap().stopping);
        assert!(host.runtime_of(&t_cmd.id).unwrap().active_run.is_some());

        // 2. Race across `fence.lock_owned().await` inside `interrupt_with_ceiling`: hold the
        //    screen fence while `InterruptWithCeiling` enters while mode is ApprovalRequired,
        //    raise runtime_mode via store append before releasing the fence, and verify the
        //    post-await ceiling check refuses BEFORE setting `stopping` or interrupting the run.
        let t_fence = make_running_thread("Fence Await Interrupt Target");
        start_run(t_fence.id.clone(), "int-race-fence-start").await;

        let fence = host.fence_lock(&t_fence.id);
        let fence_guard = fence.lock_owned().await;

        let (int_tx, int_rx) = tokio::sync::oneshot::channel();
        assert!(host.send(
            &t_fence.id,
            Msg::InterruptWithCeiling {
                run_id: None,
                hold: false,
                reason: Some("race across fence await".into()),
                stopped_by: None,
                ceiling: RuntimeMode::ApprovalRequired,
                reply: int_tx,
            },
        ));
        // Let the actor dequeue InterruptWithCeiling and park on `fence.lock_owned().await`.
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
        // Raise mode while the interrupt is parked on the fence lock.
        host.append(
            &t_fence.id,
            vec![LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    runtime_mode: Some(RuntimeMode::FullAccess),
                    ..Default::default()
                },
            ))],
        )
        .expect("raise mode during fence await");
        drop(fence_guard);

        let err = int_rx
            .await
            .unwrap()
            .expect_err("post-await ceiling check must refuse interrupt");
        assert_eq!(err.code, crate::api::Reason::RuntimeModeEscalationDenied);
        assert!(
            !host.runtime_of(&t_fence.id).unwrap().stopping,
            "refused interrupt must not set runtime stopping flag"
        );
        assert!(
            host.runtime_of(&t_fence.id).unwrap().active_run.is_some(),
            "refused interrupt must not terminate the active run"
        );
        assert!(
            !fake.calls().iter().any(|call| matches!(
                call,
                FakeCall::Interrupt { thread_id, .. }
                    if *thread_id == t_cmd.id || *thread_id == t_fence.id
            )),
            "engine interrupt must never be sent after runtime mode raise"
        );

        host.shutdown().await;
    }

    #[tokio::test]
    async fn watch_for_inbox_is_tracked_aborted_on_shutdown_and_refused_after_shutdown() {
        use crate::engine::fake::{FakeEngine, FakeScript};
        use goat2_contracts::{InputId, RuntimeMode};

        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ThreadStore> =
            Arc::new(LaneAStore::open(dir.path()).expect("open store").0);
        let opts = HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "ui-token".into(),
            dir.path().display().to_string(),
        );
        let fake = Arc::new(FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        }));
        let stall = StallRecorder::open(dir.path()).unwrap();
        let host = Host::open(opts.clone(), store, fake, stall).unwrap();

        let thread = create_thread(
            &host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::User,
                side_chat_of: None,
                title: "Inbox Watch Shutdown".into(),
                bot_id: None,
                parent: None,
                launched_by: None,
                engine: EngineConfig {
                    interaction_mode: None,
                    provider_instance_id: "codex".into(),
                    model_selection: goat2_contracts::ModelSelection {
                        instance_id: "codex".into(),
                        model: "gpt-test".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::ApprovalRequired,
                    cwd: dir.path().display().to_string(),
                },
                bot_work_kind: None,
            },
        )
        .expect("create target thread");

        let tasks_before = host.tracked_tasks();
        let owner = ThreadId::from("client:tok-inbox-shutdown");
        let input = InputId::from("in-shutdown-1");
        let watch = host
            .watch_for_inbox(&owner, &thread.id, &input, 0)
            .expect("watch_for_inbox started");
        assert_eq!(watch, crate::api::InboxWatch::Started);
        assert!(
            host.tracked_tasks() > tasks_before,
            "watch_for_inbox must register its spawned task in host.inner.tasks"
        );

        // Shutting down must abort & drain the watch task so `Host` (and `store.lock`) drops cleanly.
        host.shutdown().await;

        // Calling watch_for_inbox after shutdown must not spawn any new task.
        let tasks_after_shutdown = host.tracked_tasks();
        let post_shutdown =
            host.watch_for_inbox(&owner, &thread.id, &InputId::from("in-shutdown-after"), 0);
        assert!(
            post_shutdown.is_err(),
            "watch_for_inbox after shutdown must refuse without spawning: {post_shutdown:?}"
        );
        assert_eq!(
            host.tracked_tasks(),
            tasks_after_shutdown,
            "watch_for_inbox after shutdown must not track or spawn any task"
        );

        // Drop the local `Host` handle; if a detached watch_for_inbox task leaked an `Arc<Inner>`,
        // reopening the store at the same data_dir immediately would fail on `store.lock`.
        drop(host);
        let reopened = LaneAStore::open(dir.path());
        assert!(
            reopened.is_ok(),
            "reopening store after host.shutdown() + drop must succeed (no leaked watch_for_inbox holding Host): {:?}",
            reopened.err()
        );
    }

    #[tokio::test]
    async fn p2_2_refresh_send_inbox_reattaches_local_external_mailbox_watcher_after_restart() {
        use crate::api::McpHost as _;
        use crate::auth::{
            ACTIVE_OUTSIDE_CLIENT, ClientTokenMode, CreateClientTokenRequest,
            SCOPE_ORCHESTRATION_OPERATE, SCOPE_ORCHESTRATION_READ,
        };
        use crate::core::external_mailbox::MAILBOX_PAGE_MAX_BYTES;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use goat2_contracts::{
            InputAccepted, InputId, InputSource, ItemCompleted, ItemId, LogEvent, MessageId,
            RunFinished, RunId, RunOutcome, RunStarted, RuntimeMode, TurnItem, TurnItemBody,
            TurnItemStatus,
        };
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ThreadStore> =
            Arc::new(LaneAStore::open(dir.path()).expect("open store").0);
        let opts = HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "ui-token".into(),
            dir.path().display().to_string(),
        );
        let fake = Arc::new(FakeEngine::new(FakeScript::default()));
        let stall = StallRecorder::open(dir.path()).unwrap();
        let host = Host::open(opts, store, fake, stall).unwrap();

        let thread = create_thread(
            &host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::User,
                side_chat_of: None,
                title: "Replay After Restart".into(),
                bot_id: None,
                parent: None,
                launched_by: None,
                engine: EngineConfig {
                    interaction_mode: None,
                    provider_instance_id: "codex".into(),
                    model_selection: goat2_contracts::ModelSelection {
                        instance_id: "codex".into(),
                        model: "gpt-test".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: dir.path().display().to_string(),
                },
                bot_work_kind: None,
            },
        )
        .expect("create target thread");

        let created = host
            .inner
            .client_tokens
            .create(CreateClientTokenRequest {
                label: "ext-replay".into(),
                mode: Some(ClientTokenMode::FullAccess),
                scopes: Some(vec![
                    SCOPE_ORCHESTRATION_READ.to_owned(),
                    SCOPE_ORCHESTRATION_OPERATE.to_owned(),
                ]),
                ttl_secs: Some(3600),
            })
            .unwrap();
        let grant = host.inner.client_tokens.verify(&created.token).unwrap();
        let caller = Caller {
            process_generation: 1,
            thread_id: ThreadId::new(format!("client:{}", grant.token_id)),
            run_id: RunId::new("client"),
            kind: ThreadKind::User,
        };

        let now = crate::core::external_mailbox::now_unix_ms();
        let reg = host
            .inner
            .external_mailboxes
            .register(&grant.token_id, Some("replay-peer"), None, Some(3600), now)
            .unwrap();

        // Simulate a thread input + final assistant reply persisted in the log while no watcher
        // was alive (as happens across a `goat2-host` restart).
        let input_id = InputId::new("in_replay_restart_1");
        let run_id = RunId::new("run_replay_restart_1");
        let before_seq = host
            .inner
            .store
            .card(&thread.id)
            .map_or(0, |c| c.applied_seq);
        host.append(
            &thread.id,
            vec![
                LogEvent::InputAccepted(InputAccepted {
                    input_id: input_id.clone(),
                    client_request_id: "mcp:client:send:key-1".into(),
                    from: InputSource::System,
                    created_by: Some(goat2_contracts::Actor::Agent),
                    sender_thread_id: None,
                    creation_source: Some(goat2_contracts::CreationSource::Mcp),
                    kind: None,
                    source: None,
                    request_hash: None,
                    starts_run: true,
                    text: "ping after restart".into(),
                    attachments: Vec::new(),
                    context_records: Vec::new(),
                    mode: crate::core::actor::agent_send_mode(None).unwrap(),
                    model_override: None,
                }),
                LogEvent::RunStarted(RunStarted {
                    run_id: run_id.clone(),
                    input_ids: vec![input_id.clone()],
                    generation: 1,
                    engine_ref: None,
                }),
                LogEvent::ItemCompleted(Box::new(ItemCompleted {
                    run_id: run_id.clone(),
                    item: TurnItem {
                        id: ItemId::new("msg_replay_1"),
                        thread_id: thread.id.clone(),
                        run_id: Some(run_id.clone()),
                        provider_thread_id: None,
                        provider_turn_id: None,
                        native_item_ref: None,
                        parent_item_id: None,
                        ordinal: 1,
                        status: TurnItemStatus::Completed,
                        title: None,
                        started_at: None,
                        completed_at: None,
                        updated_at: "2026-12-07T00:00:00Z".into(),
                        body: TurnItemBody::AssistantMessage {
                            phase: None,
                            delivery: None,
                            message_id: MessageId::new("msg_replay_1"),
                            text: "replayed final answer after restart".into(),
                            attachments: None,
                            streaming: false,
                        },
                    },
                    engine_locator: None,
                    blob: None,
                })),
                LogEvent::RunFinished(RunFinished {
                    run_id: run_id.clone(),
                    outcome: RunOutcome::Completed,
                    reason: None,
                    stopped_by: None,
                    token_usage: None,
                    model_unavailable: None,
                }),
            ],
        )
        .unwrap();

        // Replay cached keyed `thread.send` outcome (even without `inbox` field, and also with it)
        // through `refresh_send_inbox`.
        let cached = SurfaceResult::ok(json!({
            "threadId": thread.id,
            "inputId": input_id,
            "baselineSeq": before_seq,
            "replyTo": reg.peer_id,
        }));
        let _ = ACTIVE_OUTSIDE_CLIENT
            .scope(
                Some(grant.clone()),
                host.refresh_send_inbox(&caller, cached),
            )
            .await;

        let mut delivered = false;
        for _ in 0..40 {
            let page = host
                .inner
                .external_mailboxes
                .read(
                    &grant.token_id,
                    &reg.peer_id,
                    &reg.mailbox_token,
                    0,
                    Some(10),
                    MAILBOX_PAGE_MAX_BYTES,
                    crate::core::external_mailbox::now_unix_ms(),
                )
                .unwrap();
            if page
                .messages
                .iter()
                .any(|m| m.text.contains("replayed final answer after restart"))
            {
                delivered = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        host.shutdown().await;
        assert!(
            delivered,
            "refresh_send_inbox must re-attach watch_for_external_mailbox for keyed replyTo replay after restart"
        );
    }

    #[tokio::test]
    async fn p2_2_refresh_send_inbox_reattaches_remote_watcher_and_enforces_token_ownership() {
        use crate::api::McpHost as _;
        use crate::auth::{
            ACTIVE_OUTSIDE_CLIENT, ClientTokenMode, CreateClientTokenRequest,
            SCOPE_ORCHESTRATION_OPERATE, SCOPE_ORCHESTRATION_READ,
        };
        use crate::engine::fake::{FakeEngine, FakeScript};
        use goat2_contracts::RunId;

        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ThreadStore> =
            Arc::new(LaneAStore::open(dir.path()).expect("open store").0);
        let opts = HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "ui-token".into(),
            dir.path().display().to_string(),
        );
        let fake = Arc::new(FakeEngine::new(FakeScript::default()));
        let stall = StallRecorder::open(dir.path()).unwrap();
        let host = Host::open(opts, store, fake, stall).unwrap();

        let owner_created = host
            .inner
            .client_tokens
            .create(CreateClientTokenRequest {
                label: "owner-remote".into(),
                mode: Some(ClientTokenMode::FullAccess),
                scopes: Some(vec![
                    SCOPE_ORCHESTRATION_READ.to_owned(),
                    SCOPE_ORCHESTRATION_OPERATE.to_owned(),
                ]),
                ttl_secs: Some(3600),
            })
            .unwrap();
        let owner_grant = host
            .inner
            .client_tokens
            .verify(&owner_created.token)
            .unwrap();
        let owner_caller = Caller {
            process_generation: 1,
            thread_id: ThreadId::new(format!("client:{}", owner_grant.token_id)),
            run_id: RunId::new("client"),
            kind: ThreadKind::User,
        };

        let other_created = host
            .inner
            .client_tokens
            .create(CreateClientTokenRequest {
                label: "other-remote".into(),
                mode: Some(ClientTokenMode::FullAccess),
                scopes: Some(vec![
                    SCOPE_ORCHESTRATION_READ.to_owned(),
                    SCOPE_ORCHESTRATION_OPERATE.to_owned(),
                ]),
                ttl_secs: Some(3600),
            })
            .unwrap();
        let other_grant = host
            .inner
            .client_tokens
            .verify(&other_created.token)
            .unwrap();
        let other_caller = Caller {
            process_generation: 1,
            thread_id: ThreadId::new(format!("client:{}", other_grant.token_id)),
            run_id: RunId::new("client"),
            kind: ThreadKind::User,
        };

        let now = crate::core::external_mailbox::now_unix_ms();
        let reg = host
            .inner
            .external_mailboxes
            .register(
                &owner_grant.token_id,
                Some("remote-replay"),
                None,
                Some(3600),
                now,
            )
            .unwrap();

        // Remote thread.send result has `host` + `replyTo` and NO `inbox` field.
        let remote_cached = SurfaceResult::ok(json!({
            "threadId": "thr_remote_99",
            "inputId": "in_remote_99",
            "baselineSeq": 7,
            "host": "peer-remote-alpha",
            "replyTo": reg.peer_id,
        }));

        // 1. Wrong MCP client token MUST NOT attach a remote watcher.
        let tasks_before_rogue = host.tracked_tasks();
        let _ = ACTIVE_OUTSIDE_CLIENT
            .scope(
                Some(other_grant),
                host.refresh_send_inbox(&other_caller, remote_cached.clone()),
            )
            .await;
        assert_eq!(
            host.tracked_tasks(),
            tasks_before_rogue,
            "cross-token replay must not spawn a remote external mailbox watcher"
        );

        // 2. If the exact (peer_id, host_key, thread_id, input_id) watcher is already active,
        //    refresh_send_inbox must deduplicate and spawn 0 extra tasks.
        let pre_guard = host
            .inner
            .external_mailboxes
            .acquire_watcher(
                reg.peer_id.clone(),
                "peer-remote-alpha",
                "thr_remote_99",
                "in_remote_99",
            )
            .unwrap();
        let tasks_while_held = host.tracked_tasks();
        let _ = ACTIVE_OUTSIDE_CLIENT
            .scope(
                Some(owner_grant.clone()),
                host.refresh_send_inbox(&owner_caller, remote_cached.clone()),
            )
            .await;
        assert_eq!(
            host.tracked_tasks(),
            tasks_while_held,
            "active watcher dedup guard must prevent duplicate remote watcher spawn"
        );
        drop(pre_guard);

        // 3. After restart (no active watcher guard), owner replay MUST spawn the remote watcher
        //    even though `inbox` is absent!
        let tasks_before_owner = host.tracked_tasks();
        let _ = ACTIVE_OUTSIDE_CLIENT
            .scope(
                Some(owner_grant),
                host.refresh_send_inbox(&owner_caller, remote_cached),
            )
            .await;
        assert_eq!(
            host.tracked_tasks(),
            tasks_before_owner + 1,
            "owner remote replay without `inbox` must re-attach watch_remote_for_external_mailbox"
        );

        host.shutdown().await;
    }

    #[tokio::test]
    async fn p1_5_and_p2_3b_remote_watch_needs_human_backoff_early_exit_and_long_peer_host() {
        use super::{
            REMOTE_MAILBOX_NEEDS_HUMAN_BACKOFF_INITIAL, REMOTE_MAILBOX_NEEDS_HUMAN_BACKOFF_MAX,
            RemoteMailboxWatchConfig, RemoteMailboxWatchTarget,
            run_remote_external_mailbox_watch_loop,
        };
        use crate::core::external_mailbox::MAILBOX_PAGE_MAX_BYTES;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use goat2_contracts::InputId;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ThreadStore> =
            Arc::new(LaneAStore::open(dir.path()).expect("open store").0);
        let opts = HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "ui-token".into(),
            dir.path().display().to_string(),
        );
        let fake = Arc::new(FakeEngine::new(FakeScript::default()));
        let stall = StallRecorder::open(dir.path()).unwrap();
        let host = Host::open(opts, store, fake, stall).unwrap();

        let now = crate::core::external_mailbox::now_unix_ms();
        let reg = host
            .inner
            .external_mailboxes
            .register("tok_remote_w", Some("remote-w"), None, Some(3600), now)
            .unwrap();
        let thread = ThreadId::new("thr_remote_backoff");
        let input = InputId::new("in_remote_backoff");

        // 1. `outcome: "needs_human"` backs off cleanly (<= 2 calls in 250ms, never a tight hot-loop).
        let ok_calls = Arc::new(AtomicUsize::new(0));
        let ok_calls_ref = ok_calls.clone();
        run_remote_external_mailbox_watch_loop(
            &host,
            RemoteMailboxWatchTarget {
                peer_host: "peer-needs-human",
                peer_id: &reg.peer_id,
                remote_thread: &thread,
                remote_input: &input,
                after_seq: 0,
                cfg: RemoteMailboxWatchConfig {
                    max_total: Duration::from_millis(250),
                    needs_human_initial_backoff: Duration::from_millis(120),
                    needs_human_max_backoff: Duration::from_millis(250),
                },
            },
            move |_cursor| {
                let c = ok_calls_ref.clone();
                async move {
                    c.fetch_add(1, Ordering::SeqCst);
                    SurfaceResult::ok(json!({ "outcome": "needs_human", "nextAfterSeq": 1 }))
                }
            },
        )
        .await;
        let ok_count = ok_calls.load(Ordering::SeqCst);
        assert!(
            (1..=2).contains(&ok_count),
            "expected 1..=2 polls in 250ms on outcome=needs_human, got {ok_count}"
        );

        // 2. `SurfaceResult::NeedsHuman` with production constants (2s -> 5s) polls <= 1 time in 250ms.
        let variant_calls = Arc::new(AtomicUsize::new(0));
        let variant_calls_ref = variant_calls.clone();
        run_remote_external_mailbox_watch_loop(
            &host,
            RemoteMailboxWatchTarget {
                peer_host: "peer-needs-human-variant",
                peer_id: &reg.peer_id,
                remote_thread: &thread,
                remote_input: &input,
                after_seq: 0,
                cfg: RemoteMailboxWatchConfig {
                    max_total: Duration::from_millis(250),
                    needs_human_initial_backoff: REMOTE_MAILBOX_NEEDS_HUMAN_BACKOFF_INITIAL,
                    needs_human_max_backoff: REMOTE_MAILBOX_NEEDS_HUMAN_BACKOFF_MAX,
                },
            },
            move |_cursor| {
                let c = variant_calls_ref.clone();
                async move {
                    c.fetch_add(1, Ordering::SeqCst);
                    SurfaceResult::NeedsHuman {
                        handoff: crate::api::Handoff {
                            handoff_id: "req_1".into(),
                            approval: None,
                            kind: "approval".into(),
                            title: "approval needed".into(),
                            state: "pending".into(),
                            expires_at: None,
                            target_path: "thread.wait".into(),
                        },
                        next: None,
                        cell_abort: None,
                    }
                }
            },
        )
        .await;
        assert_eq!(
            variant_calls.load(Ordering::SeqCst),
            1,
            "production 2s..5s backoff must allow only 1 NeedsHuman poll in 250ms"
        );

        // 3. P2-3 Part B: 80-char `peer_host` remote auto-reply succeeds without hitting the
        //    128-char clientRequestId limit or silently dropping the reply!
        let long_host = "h".repeat(80);
        let long_thread = ThreadId::new("thr_very_long_remote_thread_identifier_1234567890");
        let long_input = InputId::new("in_very_long_remote_input_identifier_1234567890");
        run_remote_external_mailbox_watch_loop(
            &host,
            RemoteMailboxWatchTarget {
                peer_host: &long_host,
                peer_id: &reg.peer_id,
                remote_thread: &long_thread,
                remote_input: &long_input,
                after_seq: 0,
                cfg: RemoteMailboxWatchConfig {
                    max_total: Duration::from_secs(2),
                    needs_human_initial_backoff: Duration::from_millis(50),
                    needs_human_max_backoff: Duration::from_millis(100),
                },
            },
            |_cursor| async {
                SurfaceResult::ok(json!({
                    "outcome": "replied",
                    "replyText": "remote reply from 80-char peer host",
                    "nextAfterSeq": 2,
                }))
            },
        )
        .await;
        let page = host
            .inner
            .external_mailboxes
            .read(
                "tok_remote_w",
                &reg.peer_id,
                &reg.mailbox_token,
                0,
                Some(10),
                MAILBOX_PAGE_MAX_BYTES,
                crate::core::external_mailbox::now_unix_ms(),
            )
            .unwrap();
        assert_eq!(page.messages.len(), 1);
        assert_eq!(page.messages[0].from_host, long_host);
        assert_eq!(page.messages[0].text, "remote reply from 80-char peer host");

        // 4. Closing the mailbox causes the remote watch loop to exit early (well before 5s).
        let close_calls = Arc::new(AtomicUsize::new(0));
        let close_calls_ref = close_calls.clone();
        let host_for_close = host.clone();
        let peer_for_close = reg.peer_id.clone();
        let tok_for_close = reg.mailbox_token.clone();
        let started = tokio::time::Instant::now();
        run_remote_external_mailbox_watch_loop(
            &host,
            RemoteMailboxWatchTarget {
                peer_host: "peer-close-early",
                peer_id: &reg.peer_id,
                remote_thread: &thread,
                remote_input: &input,
                after_seq: 0,
                cfg: RemoteMailboxWatchConfig {
                    max_total: Duration::from_secs(5),
                    needs_human_initial_backoff: Duration::from_millis(30),
                    needs_human_max_backoff: Duration::from_millis(60),
                },
            },
            move |_cursor| {
                let c = close_calls_ref.clone();
                let h = host_for_close.clone();
                let p = peer_for_close.clone();
                let t = tok_for_close.clone();
                async move {
                    if c.fetch_add(1, Ordering::SeqCst) == 0 {
                        let _ = h.inner.external_mailboxes.close(
                            "tok_remote_w",
                            &p,
                            &t,
                            crate::core::external_mailbox::now_unix_ms(),
                        );
                    }
                    SurfaceResult::ok(json!({ "outcome": "needs_human" }))
                }
            },
        )
        .await;
        assert_eq!(close_calls.load(Ordering::SeqCst), 1);
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "closed mailbox must terminate remote watcher promptly, elapsed={:?}",
            started.elapsed()
        );

        // 5. After host.shutdown(), remote watch loop exits immediately with 0 polls.
        let reg2 = host
            .inner
            .external_mailboxes
            .register("tok_remote_w", Some("remote-w2"), None, Some(3600), now)
            .unwrap();
        host.shutdown().await;
        let post_shutdown_calls = Arc::new(AtomicUsize::new(0));
        let post_shutdown_ref = post_shutdown_calls.clone();
        run_remote_external_mailbox_watch_loop(
            &host,
            RemoteMailboxWatchTarget {
                peer_host: "peer-post-shutdown",
                peer_id: &reg2.peer_id,
                remote_thread: &thread,
                remote_input: &input,
                after_seq: 0,
                cfg: RemoteMailboxWatchConfig {
                    max_total: Duration::from_secs(2),
                    needs_human_initial_backoff: Duration::from_millis(50),
                    needs_human_max_backoff: Duration::from_millis(100),
                },
            },
            move |_cursor| {
                let c = post_shutdown_ref.clone();
                async move {
                    c.fetch_add(1, Ordering::SeqCst);
                    SurfaceResult::ok(json!({ "outcome": "needs_human" }))
                }
            },
        )
        .await;
        assert_eq!(post_shutdown_calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn p1_5b_watch_for_external_mailbox_dedups_and_releases_on_shutdown() {
        use crate::engine::fake::{FakeEngine, FakeScript};
        use goat2_contracts::{InputId, RuntimeMode};
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ThreadStore> =
            Arc::new(LaneAStore::open(dir.path()).expect("open store").0);
        let opts = HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "ui-token".into(),
            dir.path().display().to_string(),
        );
        let fake = Arc::new(FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        }));
        let stall = StallRecorder::open(dir.path()).unwrap();
        let host = Host::open(opts, store, fake, stall).unwrap();

        let thread = create_thread(
            &host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::User,
                side_chat_of: None,
                title: "Dedup Watch".into(),
                bot_id: None,
                parent: None,
                launched_by: None,
                engine: EngineConfig {
                    interaction_mode: None,
                    provider_instance_id: "codex".into(),
                    model_selection: goat2_contracts::ModelSelection {
                        instance_id: "codex".into(),
                        model: "gpt-test".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: dir.path().display().to_string(),
                },
                bot_work_kind: None,
            },
        )
        .unwrap();

        let now = crate::core::external_mailbox::now_unix_ms();
        let reg = host
            .inner
            .external_mailboxes
            .register("tok_dedup_w", Some("dedup"), None, Some(3600), now)
            .unwrap();
        let input = InputId::new("in_dedup_1");

        let tasks_before = host.tracked_tasks();
        host.watch_for_external_mailbox(reg.peer_id.clone(), thread.id.clone(), input.clone(), 0);
        assert_eq!(host.tracked_tasks(), tasks_before + 1);
        assert_eq!(host.inner.external_mailboxes.active_watcher_count(), 1);

        // Duplicate call for identical (peer_id, "local", thread, input) MUST NOT spawn a 2nd task!
        host.watch_for_external_mailbox(reg.peer_id.clone(), thread.id.clone(), input.clone(), 0);
        assert_eq!(host.tracked_tasks(), tasks_before + 1);
        assert_eq!(host.inner.external_mailboxes.active_watcher_count(), 1);

        host.shutdown().await;
        // Wait briefly for aborted task to unwind and drop MailboxWatcherGuard.
        for _ in 0..40 {
            if host.inner.external_mailboxes.active_watcher_count() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(host.inner.external_mailboxes.active_watcher_count(), 0);
    }
}
