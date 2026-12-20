//! Closed-schema `ClientFrame` builders for GoatBotFull sessions, chat tabs, and approvals.
//!
//! Routine CRUD/run/toggle frame builders live in `frames_routines.rs`. Every emitted `frame_json`
//! conforms strictly to `goat2_contracts::ClientFrame`.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::domains::bot_session::frames_routines::{
    CreateScheduledTaskFrameRequest, DeleteScheduledTaskFrameRequest,
    ListScheduledTasksFrameRequest, RunScheduledTaskFrameRequest, ToggleScheduledTaskFrameRequest,
    UpdateScheduledTaskFrameRequest, build_create_scheduled_task_frame,
    build_delete_scheduled_task_frame, build_list_scheduled_tasks_frame,
    build_run_scheduled_task_frame, build_toggle_scheduled_task_frame,
    build_update_scheduled_task_frame,
};
use crate::domains::bot_session::projections::normalize_raw_thread_id;
use crate::domains::bot_session::types::{
    ApprovalDecision, BOT_SESSION_SCHEMA_VERSION, BotSessionDomainError,
};

const MAX_CLIENT_FRAME_ID_UTF16: usize = 256;
pub(crate) const MAX_TITLE_CHARS: usize = 200;

/// Wire `MachineRef` target for remote Pool Hub bot commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotWireMachineRef {
    pub node_id: String,
    pub name: String,
}

/// Wire `ExpectedPoolOwner` fence for remote Pool Hub writes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotWireExpectedPoolOwner {
    pub cluster_id: String,
    pub generation: String,
    pub roster_revision: String,
    pub node_id: String,
}

/// Output of every closed-schema `ClientFrame` builder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotClientFrameSpec {
    pub schema_version: i32,
    pub method: String,
    pub req_id: String,
    pub client_request_id: String,
    /// Full wire `ClientFrame` JSON (`type`, `reqId`, `clientRequestId`, ...).
    pub frame_json: String,
    /// Params-only JSON object (without `type`/`reqId`/`clientRequestId`) for RPC helpers.
    pub params_json: String,
}

/// Action payload for `bot_chat_tab`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum BotChatTabOpRequest {
    Open {
        #[serde(default)]
        title: Option<String>,
        #[serde(default, rename = "modelSelection")]
        model_selection: Option<Value>,
    },
    Close {
        #[serde(rename = "threadId")]
        thread_id: String,
        /// Optional primary session thread ID; when supplied, closing it is refused locally.
        #[serde(default, rename = "sessionThreadId")]
        session_thread_id: Option<String>,
    },
    Reopen {
        #[serde(default, rename = "threadId")]
        thread_id: Option<String>,
    },
}

/// Request to build a closed-schema `bot_chat_tab` `ClientFrame`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotChatTabFrameRequest {
    pub req_id: String,
    pub client_request_id: String,
    pub bot_id: String,
    pub action: BotChatTabOpRequest,
    #[serde(default)]
    pub machine: Option<BotWireMachineRef>,
    #[serde(default)]
    pub expected_pool_owner: Option<BotWireExpectedPoolOwner>,
}

/// Request to build a closed-schema `reset_bot_memory` `ClientFrame`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResetBotMemoryFrameRequest {
    pub req_id: String,
    pub client_request_id: String,
    pub bot_id: String,
    #[serde(default)]
    pub machine: Option<BotWireMachineRef>,
    #[serde(default)]
    pub expected_pool_owner: Option<BotWireExpectedPoolOwner>,
}

/// Request to build a closed-schema `clear_session` `ClientFrame`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClearSessionFrameRequest {
    pub req_id: String,
    pub client_request_id: String,
    pub thread_id: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub machine: Option<BotWireMachineRef>,
}

/// Request to build a closed-schema `resolve_request` `ClientFrame` for approval responses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRespondRequest {
    pub req_id: String,
    pub client_request_id: String,
    pub thread_id: String,
    pub request_id: String,
    pub decision: ApprovalDecision,
    #[serde(default)]
    pub machine: Option<BotWireMachineRef>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub option_id: Option<String>,
    #[serde(default)]
    pub answers: Option<Map<String, Value>>,
}

/// Tagged envelope for the unified FFI `build_client_frame_json` entry point.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BotClientFrameRequest {
    BotChatTab(BotChatTabFrameRequest),
    ResetBotMemory(ResetBotMemoryFrameRequest),
    ClearSession(ClearSessionFrameRequest),
    ListScheduledTasks(ListScheduledTasksFrameRequest),
    CreateScheduledTask(CreateScheduledTaskFrameRequest),
    UpdateScheduledTask(UpdateScheduledTaskFrameRequest),
    ToggleScheduledTask(ToggleScheduledTaskFrameRequest),
    DeleteScheduledTask(DeleteScheduledTaskFrameRequest),
    RunScheduledTask(RunScheduledTaskFrameRequest),
    RespondApproval(ApprovalRespondRequest),
}

pub(crate) fn validate_frame_id(field: &str, value: &str) -> Result<String, BotSessionDomainError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(BotSessionDomainError::InvalidInput {
            field: field.to_owned(),
            reason: "must not be empty".to_owned(),
        });
    }
    if trimmed.encode_utf16().count() > MAX_CLIENT_FRAME_ID_UTF16 {
        return Err(BotSessionDomainError::InvalidInput {
            field: field.to_owned(),
            reason: "exceeds 256 UTF-16 code units".to_owned(),
        });
    }
    Ok(trimmed.to_owned())
}

fn validate_machine_id(field: &str, id: &str) -> Result<String, BotSessionDomainError> {
    let trimmed = id.trim();
    let mut bytes = trimmed.bytes();
    let Some(first) = bytes.next() else {
        return Err(BotSessionDomainError::InvalidInput {
            field: field.to_owned(),
            reason: "must not be empty".to_owned(),
        });
    };
    if trimmed.len() > 256
        || !first.is_ascii_alphanumeric()
        || !bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(BotSessionDomainError::InvalidInput {
            field: field.to_owned(),
            reason: "invalid machine identifier".to_owned(),
        });
    }
    Ok(trimmed.to_owned())
}

fn validate_positive_counter(field: &str, raw: &str) -> Result<String, BotSessionDomainError> {
    let trimmed = raw.trim();
    let valid = !trimmed.is_empty()
        && trimmed.len() <= 20
        && !trimmed.starts_with('0')
        && trimmed.bytes().all(|b| b.is_ascii_digit())
        && trimmed.parse::<u64>().is_ok();
    if !valid {
        return Err(BotSessionDomainError::InvalidInput {
            field: field.to_owned(),
            reason: "must be a positive decimal integer string".to_owned(),
        });
    }
    Ok(trimmed.to_owned())
}

fn encode_machine_ref(m: &BotWireMachineRef) -> Result<Value, BotSessionDomainError> {
    let node_id = validate_machine_id("machine.nodeId", &m.node_id)?;
    let name = m.name.trim();
    if name.is_empty()
        || name.len() > 256
        || name
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return Err(BotSessionDomainError::InvalidInput {
            field: "machine.name".to_owned(),
            reason: "must be non-empty without control characters".to_owned(),
        });
    }
    let mut obj = Map::new();
    obj.insert("nodeId".to_owned(), Value::String(node_id));
    obj.insert("name".to_owned(), Value::String(name.to_owned()));
    Ok(Value::Object(obj))
}

fn encode_expected_pool_owner(
    owner: &BotWireExpectedPoolOwner,
) -> Result<Value, BotSessionDomainError> {
    let cluster_id = validate_machine_id("expectedPoolOwner.clusterId", &owner.cluster_id)?;
    let node_id = validate_machine_id("expectedPoolOwner.nodeId", &owner.node_id)?;
    let generation = validate_positive_counter("expectedPoolOwner.generation", &owner.generation)?;
    let roster_revision =
        validate_positive_counter("expectedPoolOwner.rosterRevision", &owner.roster_revision)?;
    let mut obj = Map::new();
    obj.insert("clusterId".to_owned(), Value::String(cluster_id));
    obj.insert("generation".to_owned(), Value::String(generation));
    obj.insert("rosterRevision".to_owned(), Value::String(roster_revision));
    obj.insert("nodeId".to_owned(), Value::String(node_id));
    Ok(Value::Object(obj))
}

pub(crate) fn finalize_frame(
    method: &str,
    req_id: &str,
    client_request_id: &str,
    params: Map<String, Value>,
) -> Result<BotClientFrameSpec, BotSessionDomainError> {
    let valid_req_id = validate_frame_id("reqId", req_id)?;
    let valid_client_req_id = validate_frame_id("clientRequestId", client_request_id)?;
    let params_json = serde_json::to_string(&Value::Object(params.clone())).map_err(|e| {
        BotSessionDomainError::InvalidJson {
            reason: e.to_string(),
        }
    })?;
    let mut frame = Map::new();
    frame.insert("type".to_owned(), Value::String(method.to_owned()));
    frame.insert("reqId".to_owned(), Value::String(valid_req_id.clone()));
    frame.insert(
        "clientRequestId".to_owned(),
        Value::String(valid_client_req_id.clone()),
    );
    for (k, v) in params {
        frame.insert(k, v);
    }
    let frame_json = serde_json::to_string(&Value::Object(frame)).map_err(|e| {
        BotSessionDomainError::InvalidJson {
            reason: e.to_string(),
        }
    })?;
    Ok(BotClientFrameSpec {
        schema_version: BOT_SESSION_SCHEMA_VERSION,
        method: method.to_owned(),
        req_id: valid_req_id,
        client_request_id: valid_client_req_id,
        frame_json,
        params_json,
    })
}

/// Builds a closed-schema `bot_chat_tab` `ClientFrame`.
pub fn build_bot_chat_tab_frame(
    req: &BotChatTabFrameRequest,
) -> Result<BotClientFrameSpec, BotSessionDomainError> {
    let bot_id = validate_frame_id("botId", &req.bot_id)?;
    let mut action_obj = Map::new();
    match &req.action {
        BotChatTabOpRequest::Open {
            title,
            model_selection,
        } => {
            action_obj.insert("op".to_owned(), Value::String("open".to_owned()));
            if let Some(t) = title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                if t.chars().count() > MAX_TITLE_CHARS {
                    return Err(BotSessionDomainError::InvalidInput {
                        field: "action.title".to_owned(),
                        reason: "exceeds 200 characters".to_owned(),
                    });
                }
                action_obj.insert("title".to_owned(), Value::String(t.to_owned()));
            }
            if let Some(sel) = model_selection {
                let Some(sel_obj) = sel.as_object() else {
                    return Err(BotSessionDomainError::InvalidInput {
                        field: "action.modelSelection".to_owned(),
                        reason: "must be a JSON object".to_owned(),
                    });
                };
                if sel_obj
                    .get("instanceId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .is_none_or(str::is_empty)
                    || sel_obj
                        .get("model")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .is_none_or(str::is_empty)
                {
                    return Err(BotSessionDomainError::InvalidInput {
                        field: "action.modelSelection".to_owned(),
                        reason: "requires non-empty instanceId and model".to_owned(),
                    });
                }
                action_obj.insert("modelSelection".to_owned(), sel.clone());
            }
        }
        BotChatTabOpRequest::Close {
            thread_id,
            session_thread_id,
        } => {
            let tid = normalize_raw_thread_id(thread_id);
            let valid_tid = validate_frame_id("action.threadId", &tid)?;
            if let Some(session_tid) = session_thread_id
                .as_deref()
                .map(normalize_raw_thread_id)
                .filter(|s| !s.is_empty())
                && session_tid == valid_tid
            {
                return Err(BotSessionDomainError::CannotCloseSessionThread {
                    thread_id: valid_tid,
                });
            }
            action_obj.insert("op".to_owned(), Value::String("close".to_owned()));
            action_obj.insert("threadId".to_owned(), Value::String(valid_tid));
        }
        BotChatTabOpRequest::Reopen { thread_id } => {
            action_obj.insert("op".to_owned(), Value::String("reopen".to_owned()));
            if let Some(raw_tid) = thread_id.as_deref() {
                let tid = normalize_raw_thread_id(raw_tid);
                let valid_tid = validate_frame_id("action.threadId", &tid)?;
                action_obj.insert("threadId".to_owned(), Value::String(valid_tid));
            }
        }
    }

    let mut params = Map::new();
    params.insert("botId".to_owned(), Value::String(bot_id));
    params.insert("action".to_owned(), Value::Object(action_obj));
    if let Some(machine) = &req.machine {
        params.insert("machine".to_owned(), encode_machine_ref(machine)?);
    }
    if let Some(owner) = &req.expected_pool_owner {
        if req.machine.is_none() {
            return Err(BotSessionDomainError::InvalidInput {
                field: "expectedPoolOwner".to_owned(),
                reason: "requires machine for remote hub writes".to_owned(),
            });
        }
        params.insert(
            "expectedPoolOwner".to_owned(),
            encode_expected_pool_owner(owner)?,
        );
    }
    finalize_frame("bot_chat_tab", &req.req_id, &req.client_request_id, params)
}

/// Builds a closed-schema `reset_bot_memory` `ClientFrame`.
pub fn build_reset_bot_memory_frame(
    req: &ResetBotMemoryFrameRequest,
) -> Result<BotClientFrameSpec, BotSessionDomainError> {
    let bot_id = validate_frame_id("botId", &req.bot_id)?;
    let mut params = Map::new();
    params.insert("botId".to_owned(), Value::String(bot_id));
    if let Some(machine) = &req.machine {
        params.insert("machine".to_owned(), encode_machine_ref(machine)?);
    }
    if let Some(owner) = &req.expected_pool_owner {
        if req.machine.is_none() {
            return Err(BotSessionDomainError::InvalidInput {
                field: "expectedPoolOwner".to_owned(),
                reason: "requires machine for remote hub writes".to_owned(),
            });
        }
        params.insert(
            "expectedPoolOwner".to_owned(),
            encode_expected_pool_owner(owner)?,
        );
    }
    finalize_frame(
        "reset_bot_memory",
        &req.req_id,
        &req.client_request_id,
        params,
    )
}

/// Builds a closed-schema `clear_session` `ClientFrame`.
pub fn build_clear_session_frame(
    req: &ClearSessionFrameRequest,
) -> Result<BotClientFrameSpec, BotSessionDomainError> {
    let tid = normalize_raw_thread_id(&req.thread_id);
    let valid_tid = validate_frame_id("threadId", &tid)?;
    let mut params = Map::new();
    params.insert("threadId".to_owned(), Value::String(valid_tid));
    if let Some(reason) = req.reason.as_deref() {
        let normalized = match reason.trim() {
            "user_clear" => "user_clear",
            "bot_session_reset" => "bot_session_reset",
            _ => {
                return Err(BotSessionDomainError::InvalidInput {
                    field: "reason".to_owned(),
                    reason: "must be user_clear or bot_session_reset".to_owned(),
                });
            }
        };
        params.insert("reason".to_owned(), Value::String(normalized.to_owned()));
    }
    if let Some(machine) = &req.machine {
        params.insert("machine".to_owned(), encode_machine_ref(machine)?);
    }
    finalize_frame("clear_session", &req.req_id, &req.client_request_id, params)
}

/// Builds a closed-schema `resolve_request` `ClientFrame` for responding to a pending approval.
pub fn build_respond_approval_frame(
    req: &ApprovalRespondRequest,
) -> Result<BotClientFrameSpec, BotSessionDomainError> {
    let tid = normalize_raw_thread_id(&req.thread_id);
    let valid_tid = validate_frame_id("threadId", &tid)?;
    let valid_request_id = validate_frame_id("requestId", &req.request_id)?;
    if req.decision == ApprovalDecision::Decided
        && req
            .option_id
            .as_deref()
            .map(str::trim)
            .is_none_or(str::is_empty)
    {
        return Err(BotSessionDomainError::InvalidInput {
            field: "optionId".to_owned(),
            reason: "required when decision is decided".to_owned(),
        });
    }
    if req.decision == ApprovalDecision::Answered {
        if req.option_id.is_some() {
            return Err(BotSessionDomainError::InvalidInput {
                field: "optionId".to_owned(),
                reason: "must be omitted when decision is answered".to_owned(),
            });
        }
        if req.text.as_deref().map(str::trim).is_none_or(str::is_empty)
            && req.answers.as_ref().is_none_or(Map::is_empty)
        {
            return Err(BotSessionDomainError::InvalidInput {
                field: "text".to_owned(),
                reason: "text or answers required when decision is answered".to_owned(),
            });
        }
    }

    let mut params = Map::new();
    params.insert("threadId".to_owned(), Value::String(valid_tid));
    if let Some(machine) = &req.machine {
        params.insert("machine".to_owned(), encode_machine_ref(machine)?);
    }
    params.insert("requestId".to_owned(), Value::String(valid_request_id));
    params.insert(
        "outcome".to_owned(),
        Value::String(req.decision.wire_value().to_owned()),
    );
    if let Some(text) = req.text.as_deref() {
        params.insert("text".to_owned(), Value::String(text.to_owned()));
    }
    if let Some(option_id) = req.option_id.as_deref() {
        params.insert(
            "optionId".to_owned(),
            Value::String(validate_frame_id("optionId", option_id)?),
        );
    }
    if let Some(answers) = &req.answers {
        params.insert("answers".to_owned(), Value::Object(answers.clone()));
    }
    finalize_frame(
        "resolve_request",
        &req.req_id,
        &req.client_request_id,
        params,
    )
}

/// Unified dispatcher for building any GoatBotFull closed-schema `ClientFrame`.
pub fn build_bot_client_frame(
    req: &BotClientFrameRequest,
) -> Result<BotClientFrameSpec, BotSessionDomainError> {
    match req {
        BotClientFrameRequest::BotChatTab(r) => build_bot_chat_tab_frame(r),
        BotClientFrameRequest::ResetBotMemory(r) => build_reset_bot_memory_frame(r),
        BotClientFrameRequest::ClearSession(r) => build_clear_session_frame(r),
        BotClientFrameRequest::ListScheduledTasks(r) => build_list_scheduled_tasks_frame(r),
        BotClientFrameRequest::CreateScheduledTask(r) => build_create_scheduled_task_frame(r),
        BotClientFrameRequest::UpdateScheduledTask(r) => build_update_scheduled_task_frame(r),
        BotClientFrameRequest::ToggleScheduledTask(r) => build_toggle_scheduled_task_frame(r),
        BotClientFrameRequest::DeleteScheduledTask(r) => build_delete_scheduled_task_frame(r),
        BotClientFrameRequest::RunScheduledTask(r) => build_run_scheduled_task_frame(r),
        BotClientFrameRequest::RespondApproval(r) => build_respond_approval_frame(r),
    }
}
