//! MCP Tasks protocol (SEP-2663 `io.modelcontextprotocol/tasks` + `tasks/list` / `tasks/result`)
//! bridging GOAT's thread-scoped async `task.*` lifecycle with fail-closed authorization, bounded
//! payloads, and zero secret leakage.

use super::*;
use rmcp::model::{
    CancelTaskParams, ClientCapabilities, CustomRequest, CustomResult, DetailedTask, GetTaskParams,
    GetTaskResult, Task, TaskPayload, TaskStatus, UpdateTaskParams,
};

const MAX_TASK_ID_LEN: usize = 256;
const MAX_CURSOR_LEN: usize = 512;
const DEFAULT_LIST_LIMIT: u32 = 20;
const MAX_LIST_LIMIT: u32 = 50;
const MAX_UPDATE_INPUT_RESPONSES: usize = 32;
const DEFAULT_POLL_INTERVAL_MS: u64 = 2_000;
const FALLBACK_TIMESTAMP: &str = "1970-01-01T00:00:00Z";
const SUMMARY_MAX_CHARS: usize = 2_048;

/// Enforces that the client declared the `io.modelcontextprotocol/tasks` capability (matching
/// `rmcp`'s built-in `validate_tasks_capability` gate on `tasks/get`, `tasks/update`, and
/// `tasks/cancel`).
fn require_client_tasks_capability(ctx: &RequestContext<RoleServer>) -> Result<(), ErrorData> {
    let declared = ctx
        .client_capabilities()
        .is_some_and(|caps| caps.supports_tasks());
    if declared {
        Ok(())
    } else {
        Err(ErrorData::missing_required_client_capability(
            ClientCapabilities::builder().enable_tasks().build(),
        ))
    }
}

/// Extracts a strictly thread-scoped `McpGrant`. Outside-client tokens are refused fail-closed,
/// matching `outside_client.rs` where `task.create` / `task.read` / `task.cancel` are thread-only.
fn require_thread_grant(ctx: &RequestContext<RoleServer>) -> Result<McpGrant, ErrorData> {
    let grant = ctx
        .extensions
        .get::<axum::http::request::Parts>()
        .and_then(|p| p.extensions.get::<McpGrant>())
        .cloned()
        .ok_or_else(|| ErrorData::invalid_request("no MCP credential on this request", None))?;
    if grant.client.is_some() {
        return Err(ErrorData::invalid_request(
            "MCP tasks/* acts as the calling GOAT thread and requires an agent running inside a thread.",
            None,
        ));
    }
    Ok(grant)
}

fn validate_task_id(raw: &str) -> Result<goat2_contracts::ThreadId, ErrorData> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_TASK_ID_LEN {
        return Err(ErrorData::invalid_params(
            "taskId must be between 1 and 256 non-blank characters",
            None,
        ));
    }
    Ok(goat2_contracts::ThreadId::from(trimmed.to_owned()))
}

fn redact_value(host: &dyn McpHost, value: &mut Value) {
    host.redact_untrusted_value(value);
    let mut wrapped = SurfaceResult::ok(std::mem::take(value));
    redact_surface_result_client_tokens(&mut wrapped);
    remote_mcp_policy::redact_surface_result_remote_tokens(&mut wrapped);
    if let SurfaceResult::Ok { value: cleaned, .. } = wrapped {
        *value = cleaned;
    }
}

fn redact_error_message(host: &dyn McpHost, message: &str) -> String {
    let mut v = json!(message);
    redact_value(host, &mut v);
    v.as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| crate::auth::redact_client_tokens(message))
}

fn clamp_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max_chars).collect();
    out.push('…');
    out
}

/// Maps host task lookup/mutation errors without revealing whether a foreign task ID exists.
fn map_task_error(host: &dyn McpHost, error: api::SurfaceError) -> ErrorData {
    if error.code == ErrorCode::NotFound
        || (error.code == ErrorCode::PermissionDenied && error.reason == "not_your_child")
    {
        return ErrorData::invalid_params("Unknown task", None);
    }
    let message = redact_error_message(host, &error.message);
    match error.code {
        ErrorCode::InvalidRequest => ErrorData::invalid_params(message, None),
        ErrorCode::Internal => ErrorData::internal_error(message, None),
        _ => ErrorData::invalid_request(message, None),
    }
}

/// Translates a redacted GOAT `task.read` / `task.list` item into a SEP-2663 [`DetailedTask`].
fn detailed_task_from_value(
    host: &dyn McpHost,
    fallback_task_id: &str,
    mut raw: Value,
) -> DetailedTask {
    redact_value(host, &mut raw);
    let task_id = raw
        .get("taskId")
        .or_else(|| raw.get("threadId"))
        .and_then(Value::as_str)
        .unwrap_or(fallback_task_id)
        .to_owned();
    let card = raw.get("card");
    let updated_at = raw
        .get("updatedAt")
        .or_else(|| card.and_then(|c| c.get("updatedAt")))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(FALLBACK_TIMESTAMP)
        .to_owned();
    let created_at = raw
        .get("createdAt")
        .or_else(|| card.and_then(|c| c.get("createdAt")))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| updated_at.clone());

    let running = raw.get("running").and_then(Value::as_bool).unwrap_or(false);
    let raw_status = raw
        .get("status")
        .or_else(|| card.and_then(|c| c.get("status")))
        .and_then(Value::as_str)
        .unwrap_or("idle");
    let report = raw.get("result");
    let outcome = report
        .and_then(|r| r.get("outcome"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let summary = report
        .and_then(|r| r.get("summary"))
        .and_then(Value::as_str)
        .map(|s| clamp_chars(s, SUMMARY_MAX_CHARS));

    // Active/waiting threads (`running`, `queued`, `needs_you`) map to `Working` because
    // `tasks/update` is fail-closed and GOAT surfaces human asks via `decision.request` / `request.ask`.
    let (status, payload) = if running
        || matches!(
            raw_status,
            "running" | "queued" | "pending" | "needs_you" | "waiting"
        ) {
        (TaskStatus::Working, TaskPayload::Working)
    } else if matches!(raw_status, "cancelled" | "canceled" | "stopped")
        || matches!(outcome.as_deref(), Some("cancelled" | "canceled"))
    {
        (TaskStatus::Cancelled, TaskPayload::Cancelled)
    } else if matches!(raw_status, "failed" | "error")
        || matches!(outcome.as_deref(), Some("failed" | "error"))
    {
        let err_msg = summary.clone().unwrap_or_else(|| "Task failed".to_owned());
        let mut err_obj = serde_json::Map::new();
        err_obj.insert("code".to_owned(), json!(-32000));
        err_obj.insert("message".to_owned(), json!(err_msg));
        (TaskStatus::Failed, TaskPayload::Failed { error: err_obj })
    } else {
        let mut res_obj = serde_json::Map::new();
        res_obj.insert("taskId".to_owned(), json!(task_id));
        res_obj.insert("threadId".to_owned(), json!(task_id));
        res_obj.insert("status".to_owned(), json!(raw_status));
        if let Some(ref o) = outcome {
            res_obj.insert("outcome".to_owned(), json!(o));
        }
        if let Some(ref s) = summary {
            res_obj.insert("summary".to_owned(), json!(s));
        }
        (
            TaskStatus::Completed,
            TaskPayload::Completed { result: res_obj },
        )
    };

    let mut task = Task::new(task_id, status, created_at, updated_at);
    if let Some(msg) = summary {
        task = task.with_status_message(msg);
    }
    if status == TaskStatus::Working {
        task = task.with_poll_interval_ms(DEFAULT_POLL_INTERVAL_MS);
    }
    DetailedTask::new(task, payload)
}

async fn enforce_task_write_guards(
    host: &dyn McpHost,
    caller: &api::Caller,
    method: &str,
) -> Result<(), ErrorData> {
    if host.is_plan_mode(caller).await || host.caller_in_plan_mode(caller).await {
        return Err(ErrorData::invalid_request(
            format!("MCP {method} is blocked because this thread is in Plan mode (read-only)."),
            None,
        ));
    }
    if let Err(refused) = host.brain_fence(caller, "task.cancel").await {
        return match refused {
            SurfaceResult::Error { error } => Err(map_task_error(host, error)),
            _ => Err(ErrorData::invalid_request(
                format!("MCP {method} was refused by the host brain fence."),
                None,
            )),
        };
    }
    Ok(())
}

/// SEP-2663 `tasks/get`.
pub(super) async fn get_task(
    service: &Service,
    request: GetTaskParams,
    ctx: RequestContext<RoleServer>,
) -> Result<GetTaskResult, ErrorData> {
    let grant = require_thread_grant(&ctx)?;
    let task_id = validate_task_id(&request.task_id)?;
    let host = service.host.clone();
    let _busy = host.call_busy();
    let caller = host
        .caller(&grant)
        .await
        .map_err(|e| map_task_error(host.as_ref(), e))?;
    let raw = host
        .task_read(
            &caller,
            api::TaskReadArgs {
                task_id: task_id.clone(),
                host: None,
            },
        )
        .await;
    match raw {
        SurfaceResult::Ok { value, .. } => Ok(GetTaskResult::new(detailed_task_from_value(
            host.as_ref(),
            task_id.as_str(),
            value,
        ))),
        SurfaceResult::Error { error } => Err(map_task_error(host.as_ref(), error)),
        SurfaceResult::NeedsHuman { .. } => Err(ErrorData::invalid_request(
            "Task status lookup requires human action.",
            None,
        )),
    }
}

/// SEP-2663 `tasks/update`: fail-closed without revealing foreign task existence.
pub(super) async fn update_task(
    service: &Service,
    request: UpdateTaskParams,
    ctx: RequestContext<RoleServer>,
) -> Result<(), ErrorData> {
    let grant = require_thread_grant(&ctx)?;
    let _task_id = validate_task_id(&request.task_id)?;
    if request.input_responses.len() > MAX_UPDATE_INPUT_RESPONSES {
        return Err(ErrorData::invalid_params(
            format!("inputResponses exceeds maximum of {MAX_UPDATE_INPUT_RESPONSES} entries"),
            None,
        ));
    }
    let host = service.host.clone();
    let _busy = host.call_busy();
    let caller = host
        .caller(&grant)
        .await
        .map_err(|e| map_task_error(host.as_ref(), e))?;
    enforce_task_write_guards(host.as_ref(), &caller, "tasks/update").await?;
    // Uniform fail-closed response without probing task existence (no existence oracle).
    Err(ErrorData::invalid_params(
        "Unknown task or no pending input requests",
        None,
    ))
}

/// SEP-2663 `tasks/cancel`.
pub(super) async fn cancel_task(
    service: &Service,
    request: CancelTaskParams,
    ctx: RequestContext<RoleServer>,
) -> Result<(), ErrorData> {
    let grant = require_thread_grant(&ctx)?;
    let task_id = validate_task_id(&request.task_id)?;
    let host = service.host.clone();
    let _busy = host.call_busy();
    let caller = host
        .caller(&grant)
        .await
        .map_err(|e| map_task_error(host.as_ref(), e))?;
    enforce_task_write_guards(host.as_ref(), &caller, "tasks/cancel").await?;
    let cancel_args = api::TaskCancelArgs {
        task_id,
        reason: Some("cancelled via MCP tasks/cancel".to_owned()),
        client_request_id: None,
        host: None,
    };
    let raw = match host.brain_deadline(&caller) {
        Err(SurfaceResult::Error { error }) => return Err(map_task_error(host.as_ref(), error)),
        Err(_) => {
            return Err(ErrorData::invalid_request(
                "MCP tasks/cancel was refused by the host brain fence.",
                None,
            ));
        }
        Ok(Some(deadline)) => {
            goat2_host_ports::brain_deadline::CALL_BRAIN_DEADLINE
                .scope(deadline, host.task_cancel(&caller, cancel_args))
                .await
        }
        Ok(None) => host.task_cancel(&caller, cancel_args).await,
    };
    match raw {
        SurfaceResult::Ok { .. } => Ok(()),
        SurfaceResult::Error { error } => Err(map_task_error(host.as_ref(), error)),
        SurfaceResult::NeedsHuman { .. } => Err(ErrorData::invalid_request(
            "Task cancellation requires human approval.",
            None,
        )),
    }
}

/// Handles MCP Tasks extension custom methods (`tasks/list` and `tasks/result`).
/// Any unrecognized custom method returns `-32601` Method Not Found.
pub(super) async fn handle_custom_request(
    service: &Service,
    request: CustomRequest,
    ctx: RequestContext<RoleServer>,
) -> Result<CustomResult, ErrorData> {
    match request.method.as_str() {
        "tasks/list" => {
            require_client_tasks_capability(&ctx)?;
            list_tasks(service, request.params, ctx).await
        }
        "tasks/result" => {
            require_client_tasks_capability(&ctx)?;
            get_task_result(service, request.params, ctx).await
        }
        method => Err(ErrorData::new(
            rmcp::model::ErrorCode::METHOD_NOT_FOUND,
            format!("Method not found: {method}"),
            None,
        )),
    }
}

async fn list_tasks(
    service: &Service,
    params: Option<Value>,
    ctx: RequestContext<RoleServer>,
) -> Result<CustomResult, ErrorData> {
    let grant = require_thread_grant(&ctx)?;
    let (cursor, limit) = parse_list_params(params)?;
    let host = service.host.clone();
    let _busy = host.call_busy();
    let caller = host
        .caller(&grant)
        .await
        .map_err(|e| map_task_error(host.as_ref(), e))?;
    let raw = host
        .task_list(&caller, api::TaskListArgs { cursor, limit })
        .await;
    match raw {
        SurfaceResult::Ok { mut value, .. } => {
            redact_value(host.as_ref(), &mut value);
            let items = value
                .get("tasks")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let tasks: Vec<Task> = items
                .into_iter()
                .take(MAX_LIST_LIMIT as usize)
                .map(|item| detailed_task_from_value(host.as_ref(), "", item).task)
                .collect();
            let next_cursor = value
                .get("nextCursor")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty() && s.len() <= MAX_CURSOR_LEN)
                .map(str::to_owned);
            let mut out = json!({ "tasks": tasks });
            if let Some(next) = next_cursor {
                out["nextCursor"] = json!(next);
            }
            Ok(CustomResult::new(out))
        }
        SurfaceResult::Error { error } => Err(map_task_error(host.as_ref(), error)),
        SurfaceResult::NeedsHuman { .. } => Err(ErrorData::invalid_request(
            "Task listing requires human action.",
            None,
        )),
    }
}

fn parse_list_params(params: Option<Value>) -> Result<(Option<String>, Option<u32>), ErrorData> {
    let Some(value) = params else {
        return Ok((None, Some(DEFAULT_LIST_LIMIT)));
    };
    let Some(obj) = value.as_object() else {
        return Err(ErrorData::invalid_params(
            "tasks/list params must be an object",
            None,
        ));
    };
    for key in obj.keys() {
        if !matches!(key.as_str(), "cursor" | "limit" | "_meta") {
            return Err(ErrorData::invalid_params(
                format!("unknown tasks/list parameter: {key}"),
                None,
            ));
        }
    }
    let cursor = match obj.get("cursor") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if !s.is_empty() && s.len() <= MAX_CURSOR_LEN => Some(s.clone()),
        Some(_) => {
            return Err(ErrorData::invalid_params(
                "cursor must be a non-empty string within 512 bytes",
                None,
            ));
        }
    };
    let limit = match obj.get("limit") {
        None | Some(Value::Null) => Some(DEFAULT_LIST_LIMIT),
        Some(v) => {
            let Some(n) = v.as_u64() else {
                return Err(ErrorData::invalid_params(
                    "limit must be a positive integer",
                    None,
                ));
            };
            if n == 0 {
                return Err(ErrorData::invalid_params("limit must be at least 1", None));
            }
            Some((n.min(u64::from(MAX_LIST_LIMIT))) as u32)
        }
    };
    Ok((cursor, limit))
}

async fn get_task_result(
    service: &Service,
    params: Option<Value>,
    ctx: RequestContext<RoleServer>,
) -> Result<CustomResult, ErrorData> {
    let grant = require_thread_grant(&ctx)?;
    let task_id = parse_task_id_param(params, "tasks/result")?;
    let host = service.host.clone();
    let _busy = host.call_busy();
    let caller = host
        .caller(&grant)
        .await
        .map_err(|e| map_task_error(host.as_ref(), e))?;
    let raw = host
        .task_read(
            &caller,
            api::TaskReadArgs {
                task_id: task_id.clone(),
                host: None,
            },
        )
        .await;
    let value = match raw {
        SurfaceResult::Ok { value, .. } => value,
        SurfaceResult::Error { error } => return Err(map_task_error(host.as_ref(), error)),
        SurfaceResult::NeedsHuman { .. } => {
            return Err(ErrorData::invalid_request(
                "Task result lookup requires human action.",
                None,
            ));
        }
    };
    let detailed = detailed_task_from_value(host.as_ref(), task_id.as_str(), value);
    match detailed.payload {
        TaskPayload::Completed { result } => Ok(CustomResult::new(Value::Object(result))),
        TaskPayload::Failed { error } => {
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Task failed")
                .to_owned();
            Err(ErrorData::internal_error(message, None))
        }
        TaskPayload::Cancelled => Err(ErrorData::invalid_request("Task was cancelled", None)),
        TaskPayload::Working | TaskPayload::InputRequired { .. } => Err(ErrorData::invalid_params(
            "Task has not reached a terminal state yet",
            None,
        )),
        _ => Err(ErrorData::internal_error("Unsupported task state", None)),
    }
}

fn parse_task_id_param(
    params: Option<Value>,
    method: &str,
) -> Result<goat2_contracts::ThreadId, ErrorData> {
    let Some(Value::Object(obj)) = params else {
        return Err(ErrorData::invalid_params(
            format!("{method} params must be an object"),
            None,
        ));
    };
    for key in obj.keys() {
        if !matches!(key.as_str(), "taskId" | "_meta") {
            return Err(ErrorData::invalid_params(
                format!("unknown {method} parameter: {key}"),
                None,
            ));
        }
    }
    let raw_id = obj.get("taskId").and_then(Value::as_str).ok_or_else(|| {
        ErrorData::invalid_params("missing required string parameter: taskId", None)
    })?;
    validate_task_id(raw_id)
}
