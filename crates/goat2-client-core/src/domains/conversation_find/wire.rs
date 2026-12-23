// Parity-Pair: packages/goat2-client/src/appState/historySearch.ts
//! Closed-schema wire builders (`find_in_thread`, `search_threads` / `history_search`),
//! remote thread ID decoding, response parsers & `isOwnedAgent`/`waiting` filter projection.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::indexes::{encode_remote_machine_thread_id, js_trim};
use crate::routing::{
    MAX_MACHINE_NAME_UTF16, is_valid_host_environment_id, parse_remote_thread_id,
};

use super::ConversationFindError;
use super::find_text::{Utf16Span, clamp_utf16_safely};
pub use super::wire_parse::{parse_find_in_thread_response, parse_history_search_response};

pub const HISTORY_PAGE_SIZE: i32 = 30;
pub const HISTORY_HITS_PER_THREAD: i32 = 5;
pub const HISTORY_CONTEXT_MESSAGES: i32 = 1;
pub const HISTORY_DEBOUNCE_MS: i64 = 160;
pub const HISTORY_QUERY_MIN_UTF16: usize = 2;
pub const HISTORY_QUERY_MAX_UTF16: usize = 200;

const CLIENT_FRAME_ID_MAX_CHARS: usize = 256;
const SEARCH_LIMIT_MAX: i32 = 50;
const SEARCH_PROJECT_IDS_MAX: usize = 200;
const SEARCH_KINDS_MAX: usize = 10;
const SEARCH_HOSTS_MAX: usize = 32;
const SEARCH_HOST_ID_MAX_CHARS: usize = 128;
const SEARCH_HITS_PER_THREAD_MAX: i32 = 20;
const SEARCH_CONTEXT_MAX: i32 = 3;
const SEARCH_TIME_MAX_CHARS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistorySearchScope {
    Thread,
    Subtree,
    Project,
    All,
}

impl HistorySearchScope {
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Thread => "thread",
            Self::Subtree => "subtree",
            Self::Project => "project",
            Self::All => "all",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistorySearchHitSource {
    User,
    Assistant,
    Title,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistorySearchThreadStatus {
    Ready,
    Working,
    Waiting,
    Approval,
    Input,
    Request,
    Failed,
    Limited,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecodedRemoteThreadId {
    pub node_id: String,
    pub raw_thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireMachineRefInput {
    pub node_id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FindInThreadRequestInput {
    pub req_id: String,
    pub thread_id: String,
    pub query: String,
    #[serde(default)]
    pub machine: Option<WireMachineRefInput>,
    #[serde(default)]
    pub include_inherited: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistorySearchRequestInput {
    pub req_id: String,
    pub client_request_id: String,
    pub query: String,
    #[serde(default)]
    pub scope: Option<HistorySearchScope>,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub project_ids: Option<Vec<String>>,
    #[serde(default)]
    pub include_archived: Option<bool>,
    #[serde(default)]
    pub titles_only: Option<bool>,
    #[serde(default)]
    pub kinds: Option<Vec<String>>,
    #[serde(default)]
    pub exclude_side_chats: Option<bool>,
    #[serde(default)]
    pub limit: Option<i32>,
    #[serde(default)]
    pub offset: Option<i32>,
    #[serde(default)]
    pub hosts: Option<Vec<String>>,
    #[serde(default)]
    pub since: Option<String>,
    #[serde(default)]
    pub until: Option<String>,
    #[serde(default)]
    pub roles: Option<Vec<String>>,
    #[serde(default)]
    pub hits_per_thread: Option<i32>,
    #[serde(default)]
    pub context_messages: Option<i32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistorySearchProjectionFilter {
    #[serde(default)]
    pub owned_agents_only: bool,
    #[serde(default)]
    pub waiting_only: bool,
    #[serde(default)]
    pub include_archived: bool,
    #[serde(default)]
    pub machine_id: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub default_machine_id: Option<String>,
    #[serde(default)]
    pub highlight_query: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistorySearchHit {
    pub thread_id: String,
    pub raw_thread_id: String,
    pub title: String,
    pub source: HistorySearchHitSource,
    pub snippet: String,
    pub snippet_highlights: Vec<Utf16Span>,
    pub title_highlights: Vec<Utf16Span>,
    pub status: HistorySearchThreadStatus,
    pub is_owned_agent: bool,
    pub is_archived: bool,
    pub kind: Option<String>,
    pub project_id: Option<String>,
    pub machine_id: Option<String>,
    pub host_name: Option<String>,
    pub message_id: Option<String>,
    pub run_id: Option<String>,
    pub message_created_at: Option<String>,
    pub message_created_at_ms: Option<i64>,
    pub updated_at: Option<String>,
    pub updated_at_ms: Option<i64>,
}

/// A machine that could not answer a federated search, so its matches are missing, not absent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnavailableSearchHost {
    pub host: String,
    pub name: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistorySearchProjectedResult {
    pub hits: Vec<HistorySearchHit>,
    pub total_count: i32,
    pub has_more: bool,
    pub next_offset: Option<i32>,
    pub local_only: bool,
    pub truncated: bool,
    pub index_complete: bool,
    pub filtered_locally: bool,
    #[serde(default)]
    pub unavailable_hosts: Vec<UnavailableSearchHost>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadFindMatchCoord {
    pub entry_id: String,
    pub run_id: Option<String>,
    pub occurrence: i32,
    pub seq: i64,
    pub source_thread_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadFindResult {
    pub thread_id: String,
    pub matches: Vec<ThreadFindMatchCoord>,
    pub total: i32,
    pub truncated: bool,
    pub incomplete: bool,
    pub scanned_through_seq: i64,
    pub machine_node_id: Option<String>,
}

/// Splits a host-scoped thread ID (`<envId>::<rawThreadId>`) into `(Some(envId), rawThreadId)`.
pub fn strip_host_scoped_prefix(id: &str) -> (Option<&str>, &str) {
    let trimmed = id.trim();
    if let Some((env, rest)) = trimmed.split_once("::") {
        let env_t = env.trim();
        let rest_t = rest.trim();
        if !env_t.is_empty() {
            return (Some(env_t), rest_t);
        }
    }
    (None, trimmed)
}

/// Decodes a runtime composite remote thread ID (`goat2-remote:<encodedNodeId>:<rawThreadId>`),
/// stripping any host-scoped prefix (`envId::`) first (`BS-2` parity).
pub fn decode_remote_thread_id(id: &str) -> Option<DecodedRemoteThreadId> {
    let (_, raw) = strip_host_scoped_prefix(id);
    let parsed = parse_remote_thread_id(raw)?;
    Some(DecodedRemoteThreadId {
        node_id: parsed.machine_node_id,
        raw_thread_id: parsed.raw_thread_id,
    })
}

/// Encodes `(node_id, raw_thread_id)` into `goat2-remote:<encodedNodeId>:<rawThreadId>`.
pub fn encode_remote_thread_id(node_id: &str, raw_thread_id: &str) -> String {
    encode_remote_machine_thread_id(node_id, raw_thread_id)
}

/// Normalizes a cross-thread / history search query (`2..=200` UTF-16 units after trim,
/// surrogate-safe clamp matching `goat2_contracts::SearchQuery`).
pub fn normalize_history_query(raw: &str) -> Option<String> {
    let trimmed = js_trim(raw);
    if trimmed.encode_utf16().count() < HISTORY_QUERY_MIN_UTF16 {
        return None;
    }
    let clamped = clamp_utf16_safely(trimmed, HISTORY_QUERY_MAX_UTF16);
    let final_trimmed = js_trim(&clamped);
    if final_trimmed.encode_utf16().count() < HISTORY_QUERY_MIN_UTF16 {
        return None;
    }
    Some(final_trimmed.to_owned())
}

/// Normalizes an in-thread find query (`1..=200` UTF-16 units after Unicode whitespace trim,
/// matching host `dispatch.rs:166`).
pub fn normalize_find_in_thread_query(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let clamped = clamp_utf16_safely(trimmed, HISTORY_QUERY_MAX_UTF16);
    let final_trimmed = clamped.trim();
    if final_trimmed.is_empty() {
        return None;
    }
    Some(final_trimmed.to_owned())
}

fn validate_frame_id(field: &'static str, raw: &str) -> Result<String, ConversationFindError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.encode_utf16().count() > CLIENT_FRAME_ID_MAX_CHARS {
        return Err(ConversationFindError::InvalidInput {
            field: field.into(),
            reason: "must be 1..=256 non-blank UTF-16 code units".into(),
        });
    }
    Ok(trimmed.to_owned())
}

fn build_closed_machine_ref(machine: &WireMachineRefInput) -> Result<Value, ConversationFindError> {
    let node_id = machine.node_id.trim();
    if !is_valid_host_environment_id(node_id) {
        return Err(ConversationFindError::InvalidInput {
            field: "machine.nodeId".into(),
            reason: "must be a valid host environment id (not a Pen node id)".into(),
        });
    }
    let name = js_trim(&machine.name);
    if name.is_empty()
        || name.encode_utf16().count() > MAX_MACHINE_NAME_UTF16
        || name.chars().any(char::is_control)
        || name.contains(['\u{2028}', '\u{2029}'])
    {
        return Err(ConversationFindError::InvalidInput {
            field: "machine.name".into(),
            reason: "must be 1..=256 UTF-16 units with no control characters".into(),
        });
    }
    let mut obj = Map::new();
    obj.insert("nodeId".into(), Value::String(node_id.to_owned()));
    obj.insert("name".into(), Value::String(name.to_owned()));
    Ok(Value::Object(obj))
}

/// Builds the RPC params object for `ClientFrame::FindInThread` (omitting `type` and `reqId`).
pub fn build_find_in_thread_params(
    input: &FindInThreadRequestInput,
) -> Result<Value, ConversationFindError> {
    let query = normalize_find_in_thread_query(&input.query).ok_or_else(|| {
        ConversationFindError::InvalidInput {
            field: "query".into(),
            reason: "must be 1..=200 non-whitespace UTF-16 units".into(),
        }
    })?;

    let (wire_thread_id, resolved_machine) = match decode_remote_thread_id(&input.thread_id) {
        Some(decoded) => {
            let machine = match &input.machine {
                Some(explicit) => Some(explicit.clone()),
                None => Some(WireMachineRefInput {
                    node_id: decoded.node_id.clone(),
                    name: decoded.node_id,
                }),
            };
            (decoded.raw_thread_id, machine)
        }
        None => {
            let (_, raw) = strip_host_scoped_prefix(&input.thread_id);
            (raw.to_owned(), input.machine.clone())
        }
    };

    if wire_thread_id.is_empty() {
        return Err(ConversationFindError::InvalidInput {
            field: "threadId".into(),
            reason: "must not be empty".into(),
        });
    }

    let mut params = Map::new();
    params.insert("threadId".into(), Value::String(wire_thread_id));
    params.insert("query".into(), Value::String(query));
    if let Some(machine) = resolved_machine {
        params.insert("machine".into(), build_closed_machine_ref(&machine)?);
    }
    if let Some(include_inherited) = input.include_inherited {
        params.insert("includeInherited".into(), Value::Bool(include_inherited));
    }
    Ok(Value::Object(params))
}

/// Builds a closed-schema `ClientFrame::FindInThread` JSON frame (`reqId`-only, zero `null`s).
pub fn build_find_in_thread_frame(
    input: &FindInThreadRequestInput,
) -> Result<Value, ConversationFindError> {
    let req_id = validate_frame_id("reqId", &input.req_id)?;
    let Value::Object(mut obj) = build_find_in_thread_params(input)? else {
        return Err(ConversationFindError::InvalidInput {
            field: "params".into(),
            reason: "expected JSON object".into(),
        });
    };
    obj.insert("type".into(), Value::String("find_in_thread".into()));
    obj.insert("reqId".into(), Value::String(req_id));
    Ok(Value::Object(obj))
}

/// Builds the RPC params object for `ClientFrame::SearchThreads` (`history_search`).
pub fn build_history_search_params(
    input: &HistorySearchRequestInput,
) -> Result<Value, ConversationFindError> {
    let query = normalize_history_query(&input.query).ok_or_else(|| {
        ConversationFindError::InvalidInput {
            field: "query".into(),
            reason: "must be 2..=200 UTF-16 units after trimming".into(),
        }
    })?;

    let mut params = Map::new();
    params.insert("query".into(), Value::String(query));

    let scope = input.scope;
    if let Some(s) = scope {
        params.insert("scope".into(), Value::String(s.as_wire().into()));
    }

    let mut effective_hits_per_thread: i32 = 1;
    let mut effective_context_messages: i32 = 0;

    match scope {
        Some(HistorySearchScope::Thread | HistorySearchScope::Subtree) => {
            if input.project_ids.is_some() {
                return Err(ConversationFindError::InvalidInput {
                    field: "projectIds".into(),
                    reason: "scope thread and subtree take no projectIds".into(),
                });
            }
            if input.hosts.is_some() {
                return Err(ConversationFindError::InvalidInput {
                    field: "hosts".into(),
                    reason: "scope thread and subtree take no hosts".into(),
                });
            }
            let raw_tid = input.thread_id.as_deref().unwrap_or_default().trim();
            if raw_tid.is_empty() || decode_remote_thread_id(raw_tid).is_some() {
                return Err(ConversationFindError::InvalidInput {
                    field: "threadId".into(),
                    reason: "thread/subtree scope requires a local non-empty threadId".into(),
                });
            }
            let (_, stripped_tid) = strip_host_scoped_prefix(raw_tid);
            if stripped_tid.is_empty() {
                return Err(ConversationFindError::InvalidInput {
                    field: "threadId".into(),
                    reason: "thread/subtree scope requires a local non-empty threadId".into(),
                });
            }
            params.insert("threadId".into(), Value::String(stripped_tid.to_owned()));

            let hits_per_thread = input.hits_per_thread.unwrap_or(HISTORY_HITS_PER_THREAD);
            insert_hits_per_thread(&mut params, hits_per_thread)?;
            effective_hits_per_thread = hits_per_thread;

            let context_messages = input.context_messages.unwrap_or(HISTORY_CONTEXT_MESSAGES);
            insert_context_messages(&mut params, context_messages)?;
            effective_context_messages = context_messages;
        }
        other => {
            if input.thread_id.is_some() {
                return Err(ConversationFindError::InvalidInput {
                    field: "threadId".into(),
                    reason: "threadId needs scope thread or subtree".into(),
                });
            }
            match other {
                Some(HistorySearchScope::Project) => {
                    let pids = input
                        .project_ids
                        .as_ref()
                        .filter(|v| !v.is_empty())
                        .ok_or_else(|| ConversationFindError::InvalidInput {
                            field: "projectIds".into(),
                            reason: "project scope requires at least one projectId".into(),
                        })?;
                    insert_project_ids(&mut params, pids)?;
                }
                Some(HistorySearchScope::All) => {
                    if input.project_ids.is_some() {
                        return Err(ConversationFindError::InvalidInput {
                            field: "projectIds".into(),
                            reason: "scope all takes no projectIds".into(),
                        });
                    }
                }
                None => {
                    if let Some(pids) = &input.project_ids {
                        insert_project_ids(&mut params, pids)?;
                    }
                }
                Some(HistorySearchScope::Thread | HistorySearchScope::Subtree) => {}
            }
            if let Some(hpt) = input.hits_per_thread {
                insert_hits_per_thread(&mut params, hpt)?;
                effective_hits_per_thread = hpt;
            }
            if let Some(ctx) = input.context_messages {
                insert_context_messages(&mut params, ctx)?;
                effective_context_messages = ctx;
            }
        }
    }

    if input.hosts.is_some()
        && (input.since.is_some()
            || input.until.is_some()
            || input.roles.is_some()
            || effective_hits_per_thread > 1
            || effective_context_messages > 0)
    {
        return Err(ConversationFindError::InvalidInput {
            field: "hosts".into(),
            reason:
                "since, until, roles, hitsPerThread (>1) and contextMessages (>0) search this machine only: no hosts"
                    .into(),
        });
    }

    let limit = input.limit.unwrap_or(HISTORY_PAGE_SIZE);
    if !(1..=SEARCH_LIMIT_MAX).contains(&limit) {
        return Err(ConversationFindError::InvalidInput {
            field: "limit".into(),
            reason: "must be in 1..=50".into(),
        });
    }
    params.insert("limit".into(), Value::from(limit));

    if let Some(offset) = input.offset {
        if offset < 0 {
            return Err(ConversationFindError::InvalidInput {
                field: "offset".into(),
                reason: "must be >= 0".into(),
            });
        }
        params.insert("offset".into(), Value::from(offset));
    }
    if let Some(v) = input.include_archived {
        params.insert("includeArchived".into(), Value::Bool(v));
    }
    if let Some(v) = input.titles_only {
        params.insert("titlesOnly".into(), Value::Bool(v));
    }
    if let Some(v) = input.exclude_side_chats {
        params.insert("excludeSideChats".into(), Value::Bool(v));
    }
    if let Some(kinds) = &input.kinds {
        if kinds.len() > SEARCH_KINDS_MAX {
            return Err(ConversationFindError::InvalidInput {
                field: "kinds".into(),
                reason: "at most 10 kinds".into(),
            });
        }
        let mut arr = Vec::with_capacity(kinds.len());
        for kind in kinds {
            let normalized = kind.trim().to_ascii_lowercase();
            if !matches!(normalized.as_str(), "user" | "bot" | "worker") {
                return Err(ConversationFindError::InvalidInput {
                    field: "kinds".into(),
                    reason: format!("unknown thread kind `{normalized}`"),
                });
            }
            arr.push(Value::String(normalized));
        }
        params.insert("kinds".into(), Value::Array(arr));
    }
    if let Some(hosts) = &input.hosts {
        if hosts.is_empty() || hosts.len() > SEARCH_HOSTS_MAX {
            return Err(ConversationFindError::InvalidInput {
                field: "hosts".into(),
                reason: "must contain 1..=32 host ids".into(),
            });
        }
        let mut arr = Vec::with_capacity(hosts.len());
        for host in hosts {
            let trimmed = host.trim();
            if trimmed.is_empty() || trimmed.chars().count() > SEARCH_HOST_ID_MAX_CHARS {
                return Err(ConversationFindError::InvalidInput {
                    field: "hosts".into(),
                    reason: "host id must be 1..=128 non-blank characters".into(),
                });
            }
            arr.push(Value::String(trimmed.to_owned()));
        }
        params.insert("hosts".into(), Value::Array(arr));
    }
    if let Some(since) = &input.since {
        insert_time_bound(&mut params, "since", since)?;
    }
    if let Some(until) = &input.until {
        insert_time_bound(&mut params, "until", until)?;
    }
    if let Some(roles) = &input.roles {
        if roles.is_empty() || roles.len() > 2 {
            return Err(ConversationFindError::InvalidInput {
                field: "roles".into(),
                reason: "must contain 1..=2 roles".into(),
            });
        }
        let mut arr = Vec::with_capacity(roles.len());
        for role in roles {
            let normalized = role.trim().to_ascii_lowercase();
            if !matches!(normalized.as_str(), "user" | "assistant") {
                return Err(ConversationFindError::InvalidInput {
                    field: "roles".into(),
                    reason: format!("unknown search role `{normalized}`"),
                });
            }
            arr.push(Value::String(normalized));
        }
        params.insert("roles".into(), Value::Array(arr));
    }

    Ok(Value::Object(params))
}

fn insert_hits_per_thread(
    params: &mut Map<String, Value>,
    hits_per_thread: i32,
) -> Result<(), ConversationFindError> {
    if !(1..=SEARCH_HITS_PER_THREAD_MAX).contains(&hits_per_thread) {
        return Err(ConversationFindError::InvalidInput {
            field: "hitsPerThread".into(),
            reason: "must be in 1..=20".into(),
        });
    }
    params.insert("hitsPerThread".into(), Value::from(hits_per_thread));
    Ok(())
}

fn insert_context_messages(
    params: &mut Map<String, Value>,
    context_messages: i32,
) -> Result<(), ConversationFindError> {
    if !(0..=SEARCH_CONTEXT_MAX).contains(&context_messages) {
        return Err(ConversationFindError::InvalidInput {
            field: "contextMessages".into(),
            reason: "must be in 0..=3".into(),
        });
    }
    params.insert("contextMessages".into(), Value::from(context_messages));
    Ok(())
}

fn insert_project_ids(
    params: &mut Map<String, Value>,
    project_ids: &[String],
) -> Result<(), ConversationFindError> {
    if project_ids.len() > SEARCH_PROJECT_IDS_MAX {
        return Err(ConversationFindError::InvalidInput {
            field: "projectIds".into(),
            reason: "at most 200 projectIds".into(),
        });
    }
    let mut arr = Vec::with_capacity(project_ids.len());
    for id in project_ids {
        let trimmed = id.trim();
        if trimmed.is_empty() {
            return Err(ConversationFindError::InvalidInput {
                field: "projectIds".into(),
                reason: "projectId must not be blank".into(),
            });
        }
        arr.push(Value::String(trimmed.to_owned()));
    }
    params.insert("projectIds".into(), Value::Array(arr));
    Ok(())
}

fn insert_time_bound(
    params: &mut Map<String, Value>,
    field: &'static str,
    raw: &str,
) -> Result<(), ConversationFindError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > SEARCH_TIME_MAX_CHARS {
        return Err(ConversationFindError::InvalidInput {
            field: field.into(),
            reason: "must be 1..=64 non-blank characters".into(),
        });
    }
    params.insert(field.into(), Value::String(trimmed.to_owned()));
    Ok(())
}

/// Builds a closed-schema `ClientFrame::SearchThreads` JSON frame (`reqId` + `clientRequestId`).
pub fn build_history_search_frame(
    input: &HistorySearchRequestInput,
) -> Result<Value, ConversationFindError> {
    let req_id = validate_frame_id("reqId", &input.req_id)?;
    let client_request_id = validate_frame_id("clientRequestId", &input.client_request_id)?;
    let Value::Object(mut obj) = build_history_search_params(input)? else {
        return Err(ConversationFindError::InvalidInput {
            field: "params".into(),
            reason: "expected JSON object".into(),
        });
    };
    obj.insert("type".into(), Value::String("search_threads".into()));
    obj.insert("reqId".into(), Value::String(req_id));
    obj.insert("clientRequestId".into(), Value::String(client_request_id));
    Ok(Value::Object(obj))
}
