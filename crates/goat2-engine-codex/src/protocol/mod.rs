//! JSON-RPC envelope used by `codex app-server` over stdio: one JSON object per line, no `jsonrpc`
//! field. Requests carry `id` + `method`, notifications only `method`, responses `id` + `result`
//! or `id` + `error`.

pub mod client;
pub(crate) mod mcp_headers;
pub mod server;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INTERNAL_ERROR: i64 = -32603;

/// A JSON-RPC request id. Codex uses integers for its own requests; GOAT does too.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RpcId {
    Int(i64),
    Str(String),
}

impl std::fmt::Display for RpcId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Int(value) => write!(f, "{value}"),
            Self::Str(value) => f.write_str(value),
        }
    }
}

/// The `error` member of a JSON-RPC error response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, thiserror::Error)]
#[error("{message} (code {code})")]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    pub fn method_not_found(method: &str) -> Self {
        Self {
            code: METHOD_NOT_FOUND,
            message: format!("GOAT does not handle {method}"),
            data: None,
        }
    }
}

/// One frame read from Codex.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    Response {
        id: RpcId,
        result: Value,
    },
    Error {
        id: RpcId,
        error: RpcError,
    },
    Notification {
        method: String,
        params: Value,
    },
    Request {
        id: RpcId,
        method: String,
        params: Value,
    },
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ProtocolError {
    #[error("line is not JSON: {0}")]
    NotJson(String),
    #[error("frame is not a JSON object")]
    NotObject,
    #[error("frame has neither a method nor a result/error: {0}")]
    Unclassified(String),
    #[error("frame has an invalid id or error member: {0}")]
    BadMember(String),
}

pub fn parse_incoming(line: &str) -> Result<Incoming, ProtocolError> {
    let value: Value =
        serde_json::from_str(line).map_err(|error| ProtocolError::NotJson(error.to_string()))?;
    classify(value)
}

/// Classify an already parsed frame (used by tests and the transcript tools).
pub fn classify(value: Value) -> Result<Incoming, ProtocolError> {
    let Value::Object(mut object) = value else {
        return Err(ProtocolError::NotObject);
    };
    let id = match object.remove("id") {
        None | Some(Value::Null) => None,
        Some(raw) => Some(
            serde_json::from_value::<RpcId>(raw)
                .map_err(|error| ProtocolError::BadMember(error.to_string()))?,
        ),
    };
    let params = object.remove("params").unwrap_or(Value::Null);
    match (id, object.remove("method")) {
        (Some(id), Some(Value::String(method))) => Ok(Incoming::Request { id, method, params }),
        (None, Some(Value::String(method))) => Ok(Incoming::Notification { method, params }),
        (Some(id), None) => {
            if let Some(error) = object.remove("error") {
                let error = serde_json::from_value::<RpcError>(error)
                    .map_err(|error| ProtocolError::BadMember(error.to_string()))?;
                Ok(Incoming::Error { id, error })
            } else if let Some(result) = object.remove("result") {
                Ok(Incoming::Response { id, result })
            } else {
                Err(ProtocolError::Unclassified(
                    Value::Object(object).to_string(),
                ))
            }
        }
        (_, other) => Err(ProtocolError::Unclassified(format!(
            "method member: {other:?}"
        ))),
    }
}

fn with_params(mut frame: Map<String, Value>, params: Value) -> Value {
    if !params.is_null() {
        frame.insert("params".into(), params);
    }
    Value::Object(frame)
}

/// `{"id", "method", "params"}`.
pub fn request_frame(id: &RpcId, method: &str, params: Value) -> Value {
    let mut frame = Map::new();
    frame.insert("id".into(), json!(id));
    frame.insert("method".into(), json!(method));
    with_params(frame, params)
}

/// `{"method", "params"}`.
pub fn notification_frame(method: &str, params: Value) -> Value {
    let mut frame = Map::new();
    frame.insert("method".into(), json!(method));
    with_params(frame, params)
}

/// `{"id", "result"}`.
pub fn response_frame(id: &RpcId, result: Value) -> Value {
    json!({ "id": id, "result": result })
}

/// `{"id", "error"}`.
pub fn error_frame(id: &RpcId, error: &RpcError) -> Value {
    json!({ "id": id, "error": error })
}

/// Method names GOAT sends or reads.
pub mod methods {
    pub const INITIALIZE: &str = "initialize";
    pub const INITIALIZED: &str = "initialized";
    pub const THREAD_START: &str = "thread/start";
    pub const THREAD_RESUME: &str = "thread/resume";
    /// A new thread with the source thread's history (through `lastTurnId` when set).
    pub const THREAD_FORK: &str = "thread/fork";
    pub const THREAD_TURNS_LIST: &str = "thread/turns/list";
    /// Paginated turn metadata records (Codex 0.177.4 `thread/metadata/list`).
    pub const THREAD_METADATA_LIST: &str = "thread/metadata/list";
    /// The thread's status, without turns (a start waiting behind a refused steer reads it).
    pub const THREAD_READ: &str = "thread/read";
    pub const CONFIG_READ: &str = "config/read";
    pub const TURN_START: &str = "turn/start";
    pub const TURN_STEER: &str = "turn/steer";
    pub const TURN_INTERRUPT: &str = "turn/interrupt";
    /// Experimental: changes the running turn's model, effort, service tier or reviewer.
    pub const TURN_SETTINGS_UPDATE: &str = "turn/settings/update";
    /// Experimental: settings of the turns Codex starts later in this thread.
    pub const THREAD_SETTINGS_UPDATE: &str = "thread/settings/update";
    /// Sets a thread goal's status (GOAT sends only `{"status": "paused"}`, v1
    /// CodexAdapterV2.ts:4081,5606,6403).
    pub const THREAD_GOAL_SET: &str = "thread/goal/set";
    pub const THREAD_GOAL_GET: &str = "thread/goal/get";
    /// Experimental (checked with 0.180.0): `disabled` keeps a thread out of Codex's memories.
    pub const THREAD_MEMORY_MODE_SET: &str = "thread/memoryMode/set";
    pub const THREAD_DELETE: &str = "thread/delete";
    pub const THREAD_BACKGROUND_TERMINALS_LIST: &str = "thread/backgroundTerminals/list";
    pub const THREAD_GOAL_CLEAR: &str = "thread/goal/clear";
    pub const ACCOUNT_READ: &str = "account/read";
    pub const ACCOUNT_LOGIN_START: &str = "account/login/start";
    pub const ACCOUNT_LOGOUT: &str = "account/logout";
    pub const ACCOUNT_GATEWAY_OAUTH_LOGIN: &str = "account/gatewayOAuth/login";
    pub const ACCOUNT_GATEWAY_OAUTH_READ: &str = "account/gatewayOAuth/read";
    pub const ACCOUNT_GATEWAY_OAUTH_CANCEL: &str = "account/gatewayOAuth/cancel";
    pub const ACCOUNT_GATEWAY_OAUTH_CHANGED: &str = "account/gatewayOAuth/changed";
    pub const MODEL_LIST: &str = "model/list";
    pub const MODEL_LIST_CHANGED: &str = "model/list/changed";
    pub const MODEL_PROVIDER_AUTH_RECOVERY_STARTED: &str = "modelProvider/authRecoveryStarted";
    pub const MODEL_PROVIDER_AUTH_RECOVERY_COMPLETED: &str = "modelProvider/authRecoveryCompleted";

    pub const ERROR: &str = "error";
    pub const THREAD_STARTED: &str = "thread/started";
    pub const THREAD_STATUS_CHANGED: &str = "thread/status/changed";
    pub const THREAD_CLOSED: &str = "thread/closed";
    pub const THREAD_ARCHIVED: &str = "thread/archived";
    pub const THREAD_UNARCHIVED: &str = "thread/unarchived";
    pub const TURN_STARTED: &str = "turn/started";
    pub const TURN_COMPLETED: &str = "turn/completed";
    pub const TURN_PLAN_UPDATED: &str = "turn/plan/updated";
    pub const ITEM_STARTED: &str = "item/started";
    pub const ITEM_COMPLETED: &str = "item/completed";
    pub const AUTO_REVIEW_STARTED: &str = "item/autoApprovalReview/started";
    pub const AUTO_REVIEW_COMPLETED: &str = "item/autoApprovalReview/completed";
    pub const STRICT_REVIEW_REQUIRED: &str = "autoApprovalReview/strictReviewRequired";
    pub const GUARDIAN_WARNING: &str = "guardianWarning";
    pub const MODEL_REROUTED: &str = "model/rerouted";
    pub const SAFETY_BUFFERING_UPDATED: &str = "model/safetyBuffering/updated";
    pub const HOOK_STARTED: &str = "hook/started";
    pub const HOOK_COMPLETED: &str = "hook/completed";
    pub const AGENT_MESSAGE_DELTA: &str = "item/agentMessage/delta";
    pub const PLAN_DELTA: &str = "item/plan/delta";
    pub const REASONING_SUMMARY_DELTA: &str = "item/reasoning/summaryTextDelta";
    pub const REASONING_TEXT_DELTA: &str = "item/reasoning/textDelta";
    pub const COMMAND_OUTPUT_DELTA: &str = "item/commandExecution/outputDelta";
    pub const MCP_TOOL_CALL_PROGRESS: &str = "item/mcpToolCall/progress";
    pub const FILE_CHANGE_OUTPUT_DELTA: &str = "item/fileChange/outputDelta";
    pub const SERVER_REQUEST_RESOLVED: &str = "serverRequest/resolved";
    pub const TOKEN_USAGE_UPDATED: &str = "thread/tokenUsage/updated";
    /// A thread goal was set or changed status (pinned ThreadGoalUpdatedNotification).
    pub const THREAD_GOAL_UPDATED: &str = "thread/goal/updated";
    /// A thread goal was removed (pinned ThreadGoalClearedNotification).
    pub const THREAD_GOAL_CLEARED: &str = "thread/goal/cleared";
    pub const MCP_STARTUP_STATUS: &str = "mcpServer/startupStatus/updated";
    pub const ACCOUNT_LOGIN_COMPLETED: &str = "account/login/completed";
    /// The account's rate limits changed (sparse, see crate::usage).
    pub const ACCOUNT_RATE_LIMITS_UPDATED: &str = "account/rateLimits/updated";
    pub const ACCOUNT_RATE_LIMITS_READ: &str = "account/rateLimits/read";

    pub const COMMAND_APPROVAL: &str = "item/commandExecution/requestApproval";
    pub const FILE_CHANGE_APPROVAL: &str = "item/fileChange/requestApproval";
    pub const PERMISSIONS_APPROVAL: &str = "item/permissions/requestApproval";
    pub const USER_INPUT: &str = "item/tool/requestUserInput";
    pub const ELICITATION: &str = "mcpServer/elicitation/request";

    pub const THREAD_REALTIME_START: &str = "thread/realtime/start";
    pub const THREAD_REALTIME_STOP: &str = "thread/realtime/stop";
    pub const THREAD_REALTIME_APPEND_TEXT: &str = "thread/realtime/appendText";
    pub const THREAD_REALTIME_APPEND_SPEECH: &str = "thread/realtime/appendSpeech";
    pub const THREAD_REALTIME_LIST_VOICES: &str = "thread/realtime/listVoices";
    pub const THREAD_REALTIME_STARTED: &str = "thread/realtime/started";
    pub const THREAD_REALTIME_SDP: &str = "thread/realtime/sdp";
    pub const THREAD_REALTIME_TRANSCRIPT_DELTA: &str = "thread/realtime/transcript/delta";
    pub const THREAD_REALTIME_TRANSCRIPT_DONE: &str = "thread/realtime/transcript/done";
    pub const THREAD_REALTIME_ITEM_STARTED: &str = "thread/realtime/item/started";
    pub const THREAD_REALTIME_ITEM_TRANSCRIPT_DELTA: &str = "thread/realtime/item/transcript/delta";
    pub const THREAD_REALTIME_ITEM_COMPLETED: &str = "thread/realtime/item/completed";
    pub const THREAD_REALTIME_OUTPUT_AUDIO_DELTA: &str = "thread/realtime/outputAudio/delta";
    pub const THREAD_REALTIME_ERROR: &str = "thread/realtime/error";
    pub const THREAD_REALTIME_CLOSED: &str = "thread/realtime/closed";
}
