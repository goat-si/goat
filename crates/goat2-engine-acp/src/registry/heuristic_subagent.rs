//! Generic tool-call heuristic subagent tracking for custom ACP/CLI agents.
//!
//! When an ACP agent does not emit protocol `subagent_update` notifications, this module tracks
//! tool calls carrying `_meta.subagent` or `Task` / `Agent` tool launches as heuristic subagents:
//! - explicitly marks every heuristic subagent `stoppable: false` (preserved across reattach),
//! - maps `Interrupted` / `Cancelled` / `Canceled` / `Aborted` statuses to `Stopped`, and
//! - backs off once protocol `subagent_update` notifications are observed on the session.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex};

use goat2_contracts::TurnItemStatus;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::flavor::SubagentUpdate;
use crate::items::ToolState;

const MAX_HEURISTIC_SUBAGENTS: usize = 256;
const MAX_TRACKED_SESSIONS: usize = 64;
const DEFAULT_SESSION_KEY: &str = "";
/// Private `_meta` key stamped by [super::RegistryAgentFlavor::normalize_update] with the
/// authoritative envelope `sessionId` so concurrent sessions on a shared flavor never collide.
pub(crate) const INTERNAL_SESSION_META_KEY: &str = "goat2.internal/sessionId";

/// How a heuristic subagent was detected from a root tool call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeuristicSource {
    /// Explicit `_meta.subagent` annotation on the tool call.
    MetaSubagent,
    /// `Task` or `Agent` tool call with structured prompt/task input.
    TaskOrAgentTool,
}

/// Normalized lifecycle status for a heuristic tool-call subagent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeuristicSubagentStatus {
    Pending,
    Running,
    Completed,
    Failed,
    /// Terminal stopped state covering `Interrupted`, `Cancelled`, `Canceled`, and `Aborted`.
    Stopped,
}

impl HeuristicSubagentStatus {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Stopped)
    }

    pub fn to_turn_item_status(self) -> TurnItemStatus {
        match self {
            Self::Pending => TurnItemStatus::Pending,
            Self::Running => TurnItemStatus::Running,
            Self::Completed => TurnItemStatus::Completed,
            Self::Failed => TurnItemStatus::Failed,
            Self::Stopped => TurnItemStatus::Cancelled,
        }
    }
}

/// Map a tool-call or `_meta.subagent` status string into [HeuristicSubagentStatus].
///
/// `Interrupted`, `Cancelled`, `Canceled`, `Aborted`, `Stopped`, and `Killed` (case-insensitive)
/// all normalize to [`HeuristicSubagentStatus::Stopped`].
pub fn map_heuristic_status(raw: Option<&str>) -> HeuristicSubagentStatus {
    match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("completed" | "done" | "succeeded" | "success") => HeuristicSubagentStatus::Completed,
        Some("failed" | "error" | "errored") => HeuristicSubagentStatus::Failed,
        Some("interrupted" | "cancelled" | "canceled" | "aborted" | "stopped" | "killed") => {
            HeuristicSubagentStatus::Stopped
        }
        Some("pending" | "queued") => HeuristicSubagentStatus::Pending,
        _ => HeuristicSubagentStatus::Running,
    }
}

/// Tracked heuristic subagent record.
///
/// `stoppable` is always `false` for heuristic tool-call subagents because there is no protocol
/// child session that can be cancelled independently; this invariant is re-enforced across
/// snapshot/reattach.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeuristicSubagent {
    pub native_task_id: String,
    /// Root `toolCallId` that launched this heuristic subagent (may differ from `native_task_id`
    /// when `_meta.subagent.id` supplies a distinct task id). Preserved across reattach so
    /// subsequent metadata-free `tool_call_update` frames still resolve to this entry.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tool_call_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub status: HeuristicSubagentStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    /// Explicitly `false` for every heuristic subagent, including after reattach.
    pub stoppable: bool,
    pub source: HeuristicSource,
}

/// Serializable state snapshot preserved across session reattach.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeuristicSubagentSnapshot {
    #[serde(default)]
    pub session_id: String,
    pub protocol_subagent_update_seen: bool,
    pub subagents: Vec<HeuristicSubagent>,
}

/// Refusal returned when attempting to stop a heuristic subagent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeuristicStopRefused {
    /// Heuristic subagents have `stoppable: false` and cannot be stopped individually.
    NotStoppable { native_task_id: String },
    /// No tracked heuristic subagent matches the requested id.
    Unknown { native_task_id: String },
}

impl fmt::Display for HeuristicStopRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotStoppable { native_task_id } => write!(
                f,
                "Heuristic subagent '{native_task_id}' is not independently stoppable (stoppable: false)."
            ),
            Self::Unknown { native_task_id } => {
                write!(f, "Heuristic subagent '{native_task_id}' was not found.")
            }
        }
    }
}

impl std::error::Error for HeuristicStopRefused {}

#[derive(Default)]
struct SessionBucket {
    protocol_subagent_update_seen: bool,
    order: VecDeque<String>,
    entries: BTreeMap<String, HeuristicSubagent>,
    /// Maps `toolCallId` -> `native_task_id` so status-only or `_meta: null` updates resolve the
    /// subagent even when `_meta.subagent.id` differed from `toolCallId`.
    call_to_task: BTreeMap<String, String>,
}

impl SessionBucket {
    fn upsert(&mut self, mut record: HeuristicSubagent) -> HeuristicSubagent {
        record.stoppable = false;
        if record.tool_call_id.is_empty() {
            record.tool_call_id = record.native_task_id.clone();
        }
        let id = record.native_task_id.clone();
        if !self.entries.contains_key(&id) {
            while self.order.len() >= MAX_HEURISTIC_SUBAGENTS {
                if let Some(oldest) = self.order.pop_front()
                    && let Some(evicted) = self.entries.remove(&oldest)
                {
                    self.call_to_task.remove(&evicted.tool_call_id);
                }
            }
            self.order.push_back(id.clone());
        }
        self.call_to_task
            .insert(record.tool_call_id.clone(), id.clone());
        self.entries.insert(id, record.clone());
        record
    }

    fn resolve_task_id(&self, tool: &ToolState) -> String {
        if let Some(meta_id) = explicit_meta_task_id(tool) {
            return meta_id;
        }
        if let Some(mapped) = self.call_to_task.get(&tool.tool_call_id) {
            return mapped.clone();
        }
        tool.tool_call_id.clone()
    }
}

#[derive(Default)]
struct TrackerState {
    session_order: VecDeque<String>,
    sessions: BTreeMap<String, SessionBucket>,
}

impl TrackerState {
    fn bucket_mut(&mut self, session_id: &str) -> &mut SessionBucket {
        if !self.sessions.contains_key(session_id) {
            while self.session_order.len() >= MAX_TRACKED_SESSIONS {
                if let Some(oldest) = self.session_order.pop_front() {
                    self.sessions.remove(&oldest);
                }
            }
            self.session_order.push_back(session_id.to_owned());
        }
        self.sessions.entry(session_id.to_owned()).or_default()
    }

    fn bucket(&self, session_id: &str) -> Option<&SessionBucket> {
        self.sessions.get(session_id)
    }

    fn remove_session(&mut self, session_id: &str) {
        if self.sessions.remove(session_id).is_some() {
            self.session_order.retain(|id| id != session_id);
        }
    }
}

/// Session-scoped heuristic subagent tracker shared by [super::RegistryAgentFlavor].
#[derive(Clone, Default)]
pub struct HeuristicSubagentTracker {
    inner: Arc<Mutex<TrackerState>>,
}

impl fmt::Debug for HeuristicSubagentTracker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let count: usize = guard.sessions.values().map(|s| s.entries.len()).sum();
        f.debug_struct("HeuristicSubagentTracker")
            .field("sessions", &guard.sessions.len())
            .field("count", &count)
            .finish()
    }
}

impl HeuristicSubagentTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Restore tracker state from a reattach snapshot into `snapshot.session_id`, enforcing
    /// `stoppable = false` on every heuristic subagent entry regardless of snapshot contents.
    pub fn reattach(snapshot: HeuristicSubagentSnapshot) -> Self {
        let session_id = snapshot.session_id.clone();
        Self::reattach_session(&session_id, snapshot)
    }

    /// Restore tracker state for a specific `session_id` from a reattach snapshot, enforcing
    /// `stoppable = false` on every heuristic subagent entry regardless of snapshot contents.
    pub fn reattach_session(session_id: &str, snapshot: HeuristicSubagentSnapshot) -> Self {
        let tracker = Self::new();
        {
            let mut state = tracker.inner.lock().unwrap_or_else(|e| e.into_inner());
            let bucket = state.bucket_mut(session_id.trim());
            bucket.protocol_subagent_update_seen = snapshot.protocol_subagent_update_seen;
            for mut entry in snapshot.subagents {
                entry.stoppable = false;
                bucket.upsert(entry);
            }
        }
        tracker
    }

    /// Capture a serializable snapshot for session reattach (default session bucket).
    pub fn snapshot(&self) -> HeuristicSubagentSnapshot {
        self.snapshot_session(DEFAULT_SESSION_KEY)
    }

    /// Capture a serializable snapshot for `session_id`.
    pub fn snapshot_session(&self, session_id: &str) -> HeuristicSubagentSnapshot {
        let key = session_id.trim();
        let state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let Some(bucket) = state.bucket(key) else {
            return HeuristicSubagentSnapshot {
                session_id: key.to_owned(),
                ..Default::default()
            };
        };
        HeuristicSubagentSnapshot {
            session_id: key.to_owned(),
            protocol_subagent_update_seen: bucket.protocol_subagent_update_seen,
            subagents: bucket
                .order
                .iter()
                .filter_map(|id| bucket.entries.get(id).cloned())
                .map(|mut entry| {
                    entry.stoppable = false;
                    entry
                })
                .collect(),
        }
    }

    /// Record that protocol-level `subagent_update` events are present on the default session.
    pub fn mark_protocol_subagent_update_seen(&self) {
        self.mark_protocol_subagent_update_seen_for_session(DEFAULT_SESSION_KEY);
    }

    /// Record that protocol-level `subagent_update` events are present on `session_id`.
    pub fn mark_protocol_subagent_update_seen_for_session(&self, session_id: &str) {
        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        state
            .bucket_mut(session_id.trim())
            .protocol_subagent_update_seen = true;
    }

    pub fn protocol_subagent_update_seen(&self) -> bool {
        self.protocol_subagent_update_seen_for_session(DEFAULT_SESSION_KEY)
    }

    pub fn protocol_subagent_update_seen_for_session(&self, session_id: &str) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .bucket(session_id.trim())
            .is_some_and(|b| b.protocol_subagent_update_seen)
    }

    /// True when `session_id` has active heuristic subagents without protocol `subagent_update`
    /// notifications.
    pub fn has_active_heuristic_only_in_session(&self, session_id: &str) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .bucket(session_id.trim())
            .is_some_and(|bucket| {
                !bucket.protocol_subagent_update_seen
                    && bucket
                        .entries
                        .values()
                        .any(|entry| !entry.status.is_terminal())
            })
    }

    /// True when any tracked session has active heuristic subagents without protocol
    /// `subagent_update` notifications.
    pub fn has_active_heuristic_only(&self) -> bool {
        let state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        state.sessions.values().any(|bucket| {
            !bucket.protocol_subagent_update_seen
                && bucket
                    .entries
                    .values()
                    .any(|entry| !entry.status.is_terminal())
        })
    }

    /// True when `session_id` already tracks a heuristic subagent launched by `tool_call_id`.
    pub fn has_tool_call_in_session(&self, session_id: &str, tool_call_id: &str) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .bucket(session_id.trim())
            .is_some_and(|bucket| {
                bucket.call_to_task.contains_key(tool_call_id)
                    || bucket.entries.contains_key(tool_call_id)
            })
    }

    /// Inspect `tool` (scoping by `_meta.sessionId` when present, else default bucket) and record
    /// it as a heuristic subagent with `stoppable: false`.
    pub fn observe_tool_call(&self, tool: &ToolState) -> Option<SubagentUpdate> {
        let session = tool_session_key(tool).unwrap_or(DEFAULT_SESSION_KEY);
        self.observe_tool_call_for_session(session, tool)
    }

    /// Session-scoped variant of [Self::observe_tool_call].
    pub fn observe_tool_call_for_session(
        &self,
        session_id: &str,
        tool: &ToolState,
    ) -> Option<SubagentUpdate> {
        let session_key = session_id.trim();
        let (resolved_id, existing_source, protocol_seen) = {
            let state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            match state.bucket(session_key) {
                Some(bucket) => {
                    let key = bucket.resolve_task_id(tool);
                    let source = bucket.entries.get(&key).map(|e| e.source);
                    (key, source, bucket.protocol_subagent_update_seen)
                }
                None => (heuristic_task_id(tool), None, false),
            }
        };
        let already_tracked = existing_source.is_some();
        if protocol_seen && !already_tracked {
            return None;
        }
        let extracted = extract_heuristic_record(tool, &resolved_id, existing_source)?;
        let stored = {
            let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let bucket = state.bucket_mut(session_key);
            let merged = match bucket.entries.get(&extracted.native_task_id) {
                // Never copy prompt/result from a finished entry onto a fresh non-terminal call
                // that reused the same tool call id.
                Some(prev) if !prev.status.is_terminal() || extracted.status.is_terminal() => {
                    HeuristicSubagent {
                        native_task_id: prev.native_task_id.clone(),
                        tool_call_id: if prev.tool_call_id.is_empty() {
                            extracted.tool_call_id
                        } else {
                            prev.tool_call_id.clone()
                        },
                        title: extracted.title.or_else(|| prev.title.clone()),
                        prompt: if extracted.prompt.trim().is_empty() {
                            prev.prompt.clone()
                        } else {
                            extracted.prompt
                        },
                        model: extracted.model.or_else(|| prev.model.clone()),
                        status: extracted.status,
                        result: extracted.result.or_else(|| prev.result.clone()),
                        stoppable: false,
                        source: prev.source,
                    }
                }
                _ => extracted,
            };
            bucket.upsert(merged)
        };
        Some(SubagentUpdate {
            native_task_id: stored.native_task_id,
            child_session_id: None,
            prompt: stored.prompt,
            title: stored.title,
            model: stored.model,
            status: stored.status.to_turn_item_status(),
            result: stored.result,
        })
    }

    /// Look up one tracked heuristic subagent by id (default session bucket).
    pub fn get(&self, native_task_id: &str) -> Option<HeuristicSubagent> {
        self.get_in_session(DEFAULT_SESSION_KEY, native_task_id)
    }

    /// Look up one tracked heuristic subagent in `session_id`.
    pub fn get_in_session(
        &self,
        session_id: &str,
        native_task_id: &str,
    ) -> Option<HeuristicSubagent> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .bucket(session_id.trim())
            .and_then(|b| b.entries.get(native_task_id))
            .cloned()
    }

    /// List all tracked heuristic subagents in insertion order (default session bucket).
    pub fn list(&self) -> Vec<HeuristicSubagent> {
        self.snapshot().subagents
    }

    /// Heuristic subagents are never independently stoppable (`false`).
    pub fn is_stoppable(&self, native_task_id: &str) -> bool {
        let _ = native_task_id;
        false
    }

    /// Guard stop requests for heuristic subagents, always refusing tracked heuristic tasks.
    pub fn try_stop(&self, native_task_id: &str) -> Result<(), HeuristicStopRefused> {
        let state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let found = state
            .sessions
            .values()
            .any(|b| b.entries.contains_key(native_task_id));
        if found {
            Err(HeuristicStopRefused::NotStoppable {
                native_task_id: native_task_id.to_owned(),
            })
        } else {
            Err(HeuristicStopRefused::Unknown {
                native_task_id: native_task_id.to_owned(),
            })
        }
    }

    /// Clear runtime tracking state for one ended session without affecting sibling sessions.
    pub fn clear_session(&self, session_id: &str) {
        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        state.remove_session(session_id.trim());
    }

    /// Clear all runtime tracking state.
    pub fn clear(&self) {
        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        state.session_order.clear();
        state.sessions.clear();
    }
}

/// True when a `Task`/`Agent` or `_meta.subagent` tool call has not yet received its structured
/// input and is still non-terminal, so it should be held before projecting as a plain tool.
pub fn is_provisional_heuristic_tool(tool: &ToolState) -> bool {
    let status = map_heuristic_status(tool.status.as_deref());
    if status.is_terminal() {
        return false;
    }
    let has_meta = meta_subagent_value(tool).is_some();
    let is_named = !tool.is_mcp_tool_call() && is_task_or_agent_tool(tool);
    let task_id = heuristic_task_id(tool);
    (has_meta || is_named) && extract_heuristic_record(tool, &task_id, None).is_none()
}

/// True when a `session/update` params object carries a protocol `subagent_update` frame.
pub fn is_protocol_subagent_update(params: &Value) -> bool {
    params
        .get("update")
        .and_then(|u| u.get("sessionUpdate"))
        .and_then(Value::as_str)
        == Some("subagent_update")
}

/// Stamp the authoritative `session/update` envelope `sessionId` onto tool-call updates so
/// heuristic tracking scopes every call to its owning session regardless of agent `_meta`.
///
/// For `tool_call_update` with no `_meta`: leaves `_meta` absent for untracked calls so ordinary
/// tools keep their metadata intact, and stamps `INTERNAL_SESSION_META_KEY` when `tracker`
/// already tracks that `(sessionId, toolCallId)` so fresh post-reattach `ToolState`s resolve
/// into the right session bucket. Explicit `_meta: null` is replaced with an object carrying the
/// authoritative `sessionId`.
pub(crate) fn stamp_envelope_session(
    mut params: Value,
    tracker: &HeuristicSubagentTracker,
) -> Value {
    let Some(session_id) = params
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
    else {
        return params;
    };
    let Some(update) = params.get_mut("update").and_then(Value::as_object_mut) else {
        return params;
    };
    let kind = update
        .get("sessionUpdate")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let call_id = update
        .get("toolCallId")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default()
        .to_owned();
    match kind {
        "tool_call" => {
            let entry = update
                .entry("_meta")
                .or_insert_with(|| Value::Object(Map::new()));
            if !entry.is_object() {
                *entry = Value::Object(Map::new());
            }
            if let Some(map) = entry.as_object_mut() {
                map.insert(INTERNAL_SESSION_META_KEY.into(), Value::String(session_id));
            }
        }
        "tool_call_update" => match update.get_mut("_meta") {
            Some(Value::Object(map)) => {
                map.insert(INTERNAL_SESSION_META_KEY.into(), Value::String(session_id));
            }
            Some(Value::Null) => {
                let mut map = Map::new();
                map.insert(INTERNAL_SESSION_META_KEY.into(), Value::String(session_id));
                update.insert("_meta".into(), Value::Object(map));
            }
            None if !call_id.is_empty()
                && tracker.has_tool_call_in_session(&session_id, &call_id) =>
            {
                let mut map = Map::new();
                map.insert(INTERNAL_SESSION_META_KEY.into(), Value::String(session_id));
                update.insert("_meta".into(), Value::Object(map));
            }
            _ => {}
        },
        _ => {}
    }
    params
}

/// Authoritative session key stamped from the `session/update` envelope (falling back to
/// `_meta.sessionId` only when a tool is passed directly without envelope normalization).
pub fn tool_session_key(tool: &ToolState) -> Option<&str> {
    let meta = tool.meta.as_ref()?.as_object()?;
    meta.get(INTERNAL_SESSION_META_KEY)
        .or_else(|| meta.get("sessionId"))
        .or_else(|| meta.get("session_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn meta_subagent_value(tool: &ToolState) -> Option<&Value> {
    let value = tool.meta.as_ref()?.as_object()?.get("subagent")?;
    match value {
        Value::Bool(true) | Value::Object(_) => Some(value),
        _ => None,
    }
}

fn is_task_or_agent_tool(tool: &ToolState) -> bool {
    let exact = |value: Option<&str>| {
        value.map(str::trim).is_some_and(|name| {
            name.eq_ignore_ascii_case("task") || name.eq_ignore_ascii_case("agent")
        })
    };
    exact(tool.name.as_deref()) || exact(tool.title.as_deref())
}

fn explicit_meta_task_id(tool: &ToolState) -> Option<String> {
    meta_subagent_value(tool)
        .and_then(Value::as_object)
        .and_then(|obj| first_nonempty_str(obj, &["id", "taskId", "nativeTaskId", "subagentId"]))
}

fn heuristic_task_id(tool: &ToolState) -> String {
    explicit_meta_task_id(tool).unwrap_or_else(|| tool.tool_call_id.clone())
}

fn extract_heuristic_record(
    tool: &ToolState,
    resolved_task_id: &str,
    existing_source: Option<HeuristicSource>,
) -> Option<HeuristicSubagent> {
    let already_tracked = existing_source.is_some();
    let meta_subagent = meta_subagent_value(tool);
    let source = if meta_subagent.is_some() {
        HeuristicSource::MetaSubagent
    } else if !tool.is_mcp_tool_call() && is_task_or_agent_tool(tool) {
        HeuristicSource::TaskOrAgentTool
    } else {
        existing_source?
    };

    let meta_obj = meta_subagent.and_then(Value::as_object);
    let input_obj = tool.raw_input.as_ref().and_then(Value::as_object);

    let prompt = meta_obj
        .and_then(|o| first_nonempty_str(o, &["prompt", "task", "instructions", "message"]))
        .or_else(|| {
            input_obj.and_then(|o| {
                first_nonempty_str(
                    o,
                    &[
                        "prompt",
                        "task",
                        "instructions",
                        "description",
                        "message",
                        "query",
                    ],
                )
            })
        })
        .unwrap_or_default();

    let title = meta_obj
        .and_then(|o| first_nonempty_str(o, &["title", "name", "role", "description"]))
        .or_else(|| {
            input_obj.and_then(|o| {
                first_nonempty_str(
                    o,
                    &["description", "title", "role", "subagent_type", "name"],
                )
            })
        })
        .or_else(|| {
            tool.title
                .as_deref()
                .map(str::trim)
                .filter(|t| {
                    !t.is_empty()
                        && !t.eq_ignore_ascii_case("task")
                        && !t.eq_ignore_ascii_case("agent")
                })
                .map(str::to_owned)
        });

    let model = meta_obj
        .and_then(|o| first_nonempty_str(o, &["model"]))
        .or_else(|| input_obj.and_then(|o| first_nonempty_str(o, &["model"])));

    let tool_status = map_heuristic_status(tool.status.as_deref());
    let meta_status = meta_obj
        .and_then(|o| o.get("status"))
        .and_then(Value::as_str)
        .map(|s| map_heuristic_status(Some(s)));
    // Prefer an explicit `_meta.subagent.status` over a stale non-terminal top-level `tool.status`.
    let status = if tool_status.is_terminal() {
        tool_status
    } else if let Some(ms) = meta_status {
        ms
    } else {
        tool_status
    };

    // For Task/Agent name matching without `_meta.subagent`, require structured input (or an
    // already-tracked call) so unrelated tools with empty input are not misclassified.
    if source == HeuristicSource::TaskOrAgentTool
        && !already_tracked
        && prompt.is_empty()
        && title.is_none()
    {
        return None;
    }

    if source == HeuristicSource::MetaSubagent
        && prompt.is_empty()
        && title.is_none()
        && !already_tracked
    {
        let fallback_title = tool
            .title
            .as_deref()
            .or(tool.name.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Subagent")
            .to_owned();
        return Some(HeuristicSubagent {
            native_task_id: resolved_task_id.to_owned(),
            tool_call_id: tool.tool_call_id.clone(),
            title: Some(fallback_title),
            prompt,
            model,
            status,
            result: extract_result_text(tool, meta_obj, status),
            stoppable: false,
            source,
        });
    }

    Some(HeuristicSubagent {
        native_task_id: resolved_task_id.to_owned(),
        tool_call_id: tool.tool_call_id.clone(),
        title,
        prompt,
        model,
        status,
        result: extract_result_text(tool, meta_obj, status),
        stoppable: false,
        source,
    })
}

fn extract_result_text(
    tool: &ToolState,
    meta_obj: Option<&Map<String, Value>>,
    status: HeuristicSubagentStatus,
) -> Option<String> {
    if !status.is_terminal() {
        return None;
    }
    meta_obj
        .and_then(|o| first_nonempty_str(o, &["result", "summary", "output", "error"]))
        .or_else(|| match tool.raw_output.as_ref() {
            Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_owned()),
            Some(Value::Object(o)) => {
                first_nonempty_str(o, &["result", "summary", "content", "output", "error"])
            }
            _ => None,
        })
}

fn first_nonempty_str(map: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        map.get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn recognizes_meta_subagent_and_task_agent_calls_when_protocol_updates_absent() {
        let tracker = HeuristicSubagentTracker::new();

        let meta_tool = ToolState {
            tool_call_id: "call-1".into(),
            name: Some("delegate".into()),
            status: Some("in_progress".into()),
            meta: Some(json!({
                "subagent": {"title": "Researcher", "prompt": "Audit crate"}
            })),
            ..ToolState::default()
        };
        let u1 = tracker
            .observe_tool_call(&meta_tool)
            .expect("meta subagent");
        assert_eq!(u1.native_task_id, "call-1");
        assert_eq!(u1.title.as_deref(), Some("Researcher"));
        assert_eq!(u1.status, TurnItemStatus::Running);
        assert_eq!(u1.child_session_id, None);
        assert!(!tracker.get("call-1").expect("stored").stoppable);

        let task_tool = ToolState {
            tool_call_id: "call-2".into(),
            name: Some("Task".into()),
            status: Some("running".into()),
            raw_input: Some(json!({"prompt": "Run checks", "description": "Check runner"})),
            ..ToolState::default()
        };
        let u2 = tracker
            .observe_tool_call(&task_tool)
            .expect("Task subagent");
        assert_eq!(u2.title.as_deref(), Some("Check runner"));
        assert!(!tracker.get("call-2").expect("stored").stoppable);

        // Once protocol subagent_update is observed, new heuristic tool calls back off.
        tracker.mark_protocol_subagent_update_seen();
        let ignored = ToolState {
            tool_call_id: "call-3".into(),
            name: Some("Agent".into()),
            status: Some("running".into()),
            raw_input: Some(json!({"prompt": "Protocol handles this"})),
            ..ToolState::default()
        };
        assert!(tracker.observe_tool_call(&ignored).is_none());
    }

    #[test]
    fn preserves_stoppable_false_across_reattach_and_maps_stopped_statuses() {
        let tracker = HeuristicSubagentTracker::new();
        for (id, status_str) in [
            ("s-int", "Interrupted"),
            ("s-can", "Cancelled"),
            ("s-abr", "Aborted"),
        ] {
            let tool = ToolState {
                tool_call_id: id.into(),
                name: Some("Agent".into()),
                status: Some(status_str.into()),
                raw_input: Some(json!({"prompt": "Do work"})),
                ..ToolState::default()
            };
            let update = tracker.observe_tool_call(&tool).expect("tracked");
            assert_eq!(update.status, TurnItemStatus::Cancelled, "{status_str}");
            let record = tracker.get(id).expect("record");
            assert_eq!(record.status, HeuristicSubagentStatus::Stopped);
            assert!(!record.stoppable);
            assert_eq!(
                tracker.try_stop(id),
                Err(HeuristicStopRefused::NotStoppable {
                    native_task_id: id.into()
                })
            );
        }

        // Simulate reattach with a tampered `stoppable: true` snapshot; invariant must hold.
        let mut snap = tracker.snapshot();
        for entry in &mut snap.subagents {
            entry.stoppable = true;
        }
        let wire = serde_json::to_string(&snap).expect("serialize");
        let decoded: HeuristicSubagentSnapshot = serde_json::from_str(&wire).expect("deserialize");
        let reattached = HeuristicSubagentTracker::reattach(decoded);
        for entry in reattached.list() {
            assert!(!entry.stoppable, "reattach must preserve stoppable: false");
            assert!(!reattached.is_stoppable(&entry.native_task_id));
        }

        // Cross-session isolation + `_meta.subagent.status` overriding stale `in_progress`.
        let shared = HeuristicSubagentTracker::new();
        let s1_tool = ToolState {
            tool_call_id: "dup".into(),
            name: Some("Task".into()),
            status: Some("in_progress".into()),
            raw_input: Some(json!({"prompt": "Session A secret"})),
            meta: Some(json!({"sessionId": "s1", "subagent": {"status": "aborted"}})),
            ..ToolState::default()
        };
        let u_s1 = shared.observe_tool_call(&s1_tool).expect("s1 tracked");
        assert_eq!(u_s1.status, TurnItemStatus::Cancelled);
        let s2_tool = ToolState {
            tool_call_id: "dup".into(),
            name: Some("Task".into()),
            status: Some("running".into()),
            raw_input: Some(json!({"prompt": "Session B work"})),
            meta: Some(json!({"sessionId": "s2"})),
            ..ToolState::default()
        };
        let u_s2 = shared.observe_tool_call(&s2_tool).expect("s2 tracked");
        assert_eq!(u_s2.prompt, "Session B work");
        shared.clear_session("s1");
        assert!(shared.get_in_session("s1", "dup").is_none());
        assert!(shared.get_in_session("s2", "dup").is_some());
    }
}
