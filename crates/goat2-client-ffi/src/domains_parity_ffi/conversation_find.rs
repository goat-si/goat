//! Compact versioned-JSON UniFFI facade over `goat2_client_core::domains::conversation_find`
//! (`MIG-14`: ConversationFindEngine, History Search, NewTask Normalizer & Agent Awareness).
//!
//! ABI Diet Rule:
//! - ZERO `u64`/`u32` (or any unsigned integers) on UniFFI records, enums, or methods (signed
//!   `i64`/`i32` only) to avoid Kotlin `@JvmInline` reflection shims.
//! - Compact versioned JSON envelopes (`schemaVersion: 1`, accepting `schema_version` alias on
//!   input) on `ConversationFindHandle` (`uniffi::Object`).
//! - Zero production `.unwrap()`/`.expect()` and strictly synchronous calls only.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use goat2_client_core::domains::conversation_find::{
    AgentRunInput, AgentSnapshotInput, BackgroundWorkItemInput, BackgroundWorkPrWatchInput,
    CONVERSATION_FIND_SCHEMA_VERSION, ConversationFindEngine, ConversationFindEntry,
    ConversationFindError, FindInThreadRequestInput, HistorySearchProjectionFilter,
    HistorySearchRequestInput, NewTaskDraftNormalizeInput, NewTaskSendGateInput, VersionedEnvelope,
    extract_snippet_with_highlights, find_utf16_highlight_spans, normalize_new_task_draft,
    parse_iso8601_timestamp_ms as core_parse_iso8601_timestamp_ms, project_agent_awareness_rollup,
    resolve_new_task_send_gate,
};
use serde::{Deserialize, Serialize};

/// UniFFI error surface for [`ConversationFindHandle`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiConversationFindError {
    #[error("unsupported schema version: {version}")]
    UnsupportedSchemaVersion { version: i32 },
    #[error("invalid input `{field}`: {reason}")]
    InvalidInput { field: String, reason: String },
    #[error("invalid json: {reason}")]
    InvalidJson { reason: String },
    #[error("host response missing expected payload: {reason}")]
    MissingResponsePayload { reason: String },
    #[error("{reason}")]
    HostRejected { code: String, reason: String },
    #[error("internal state lock poisoned")]
    LockPoisoned,
}

impl From<ConversationFindError> for FfiConversationFindError {
    fn from(err: ConversationFindError) -> Self {
        match err {
            ConversationFindError::UnsupportedSchemaVersion { version } => {
                Self::UnsupportedSchemaVersion { version }
            }
            ConversationFindError::InvalidInput { field, reason } => {
                Self::InvalidInput { field, reason }
            }
            ConversationFindError::InvalidJson { reason } => Self::InvalidJson { reason },
            ConversationFindError::MissingResponsePayload { reason } => {
                Self::MissingResponsePayload { reason }
            }
            ConversationFindError::HostRejected { code, reason } => {
                Self::HostRejected { code, reason }
            }
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentAwarenessRequestPayload {
    environment_id: String,
    #[serde(default)]
    runs: Vec<AgentRunInput>,
    #[serde(default)]
    agents: Vec<AgentSnapshotInput>,
    #[serde(default)]
    remote_host_envs: BTreeMap<String, String>,
    #[serde(default)]
    background_items: Vec<BackgroundWorkItemInput>,
    #[serde(default)]
    pr_watches: Vec<BackgroundWorkPrWatchInput>,
    #[serde(default)]
    active_thread_busy: bool,
    now_ms: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EntriesPayload {
    entries: Vec<ConversationFindEntry>,
}

fn decode_envelope<T: for<'de> Deserialize<'de>>(
    raw_json: &str,
) -> Result<T, FfiConversationFindError> {
    let envelope: VersionedEnvelope<T> =
        serde_json::from_str(raw_json).map_err(|err| FfiConversationFindError::InvalidJson {
            reason: err.to_string(),
        })?;
    envelope.validate_v1().map_err(Into::into)
}

fn encode_envelope<T: Serialize>(payload: T) -> Result<String, FfiConversationFindError> {
    serde_json::to_string(&VersionedEnvelope::v1(payload)).map_err(|err| {
        FfiConversationFindError::InvalidJson {
            reason: err.to_string(),
        }
    })
}

/// Thread-safe UniFFI facade for cross-thread/in-thread conversation find, NewTask normalizer,
/// and multi-agent awareness rollups using compact versioned JSON envelopes (`schemaVersion: 1`).
#[derive(uniffi::Object)]
pub struct ConversationFindHandle {
    engine: Mutex<ConversationFindEngine>,
}

impl ConversationFindHandle {
    fn with_engine<R>(
        &self,
        f: impl FnOnce(&mut ConversationFindEngine) -> Result<R, FfiConversationFindError>,
    ) -> Result<R, FfiConversationFindError> {
        let mut guard = self
            .engine
            .lock()
            .map_err(|_| FfiConversationFindError::LockPoisoned)?;
        f(&mut guard)
    }
}

#[uniffi::export]
impl ConversationFindHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            engine: Mutex::new(ConversationFindEngine::new()),
        })
    }

    /// Returns the envelope schema version (`1`) expected and produced by this handle.
    pub fn schema_version(&self) -> i32 {
        CONVERSATION_FIND_SCHEMA_VERSION
    }

    /// Begins a generation-fenced cross-thread / scoped `search_threads` request.
    /// Input: `VersionedEnvelope<HistorySearchRequestInput>`.
    /// Output: `VersionedEnvelope<HistorySearchTicket>`.
    pub fn begin_history_search_json(
        &self,
        request_envelope_json: String,
        immediate: bool,
    ) -> Result<String, FfiConversationFindError> {
        let input: HistorySearchRequestInput = decode_envelope(&request_envelope_json)?;
        let ticket = self.with_engine(|engine| {
            engine
                .begin_history_search(&input, immediate)
                .map_err(Into::into)
        })?;
        encode_envelope(ticket)
    }

    /// Applies a host `search_threads` JSON response if `generation` is still current.
    /// Optional `filter_envelope_json`: `VersionedEnvelope<HistorySearchProjectionFilter>`.
    /// Output: `VersionedEnvelope<HistorySearchApplyOutcome>`. A host error or unreadable answer throws
    /// and leaves `history_state_json` at `failed`, so it never looks like an empty result.
    pub fn apply_history_search_response_json(
        &self,
        generation: i64,
        raw_host_json: String,
        filter_envelope_json: Option<String>,
    ) -> Result<String, FfiConversationFindError> {
        let filter = match filter_envelope_json {
            Some(raw) => decode_envelope::<HistorySearchProjectionFilter>(&raw)?,
            None => HistorySearchProjectionFilter::default(),
        };
        let outcome = self.with_engine(|engine| {
            engine
                .apply_history_search_response(generation, &raw_host_json, &filter)
                .map_err(Into::into)
        })?;
        encode_envelope(outcome)
    }

    /// Applies a host `search_threads` error or cancellation if `generation` is still current.
    /// Output: `VersionedEnvelope<HistorySearchApplyOutcome>`.
    pub fn apply_history_search_error_json(
        &self,
        generation: i64,
        message: String,
        cancelled: bool,
    ) -> Result<String, FfiConversationFindError> {
        let outcome = self.with_engine(|engine| {
            Ok(engine.apply_history_search_error(generation, message, cancelled))
        })?;
        encode_envelope(outcome)
    }

    /// Advances the history-search generation fence and returns the new active generation.
    pub fn cancel_history_search(&self) -> Result<i64, FfiConversationFindError> {
        self.with_engine(|engine| Ok(engine.cancel_history_search()))
    }

    /// Returns the current history search state wrapped in `VersionedEnvelope<HistorySearchState>`.
    pub fn history_state_json(&self) -> Result<String, FfiConversationFindError> {
        let state = self.with_engine(|engine| Ok(engine.history_state()))?;
        encode_envelope(state)
    }

    /// Begins a generation-fenced host-side `find_in_thread` scan.
    /// Input: `VersionedEnvelope<FindInThreadRequestInput>`.
    /// Output: `VersionedEnvelope<FindInThreadTicket>`.
    pub fn begin_find_in_thread_json(
        &self,
        request_envelope_json: String,
    ) -> Result<String, FfiConversationFindError> {
        let input: FindInThreadRequestInput = decode_envelope(&request_envelope_json)?;
        let ticket =
            self.with_engine(|engine| engine.begin_find_in_thread(&input).map_err(Into::into))?;
        encode_envelope(ticket)
    }

    /// Applies a `HostFrame::ThreadFindMatches` response if `generation` is still current.
    /// Output: `VersionedEnvelope<FindInThreadApplyOutcome>`. Throws on failure like
    /// `apply_history_search_response_json`.
    pub fn apply_find_in_thread_response_json(
        &self,
        generation: i64,
        raw_host_json: String,
    ) -> Result<String, FfiConversationFindError> {
        let outcome = self.with_engine(|engine| {
            engine
                .apply_find_in_thread_response(generation, &raw_host_json)
                .map_err(Into::into)
        })?;
        encode_envelope(outcome)
    }

    /// Applies a `find_in_thread` failure or cancellation if `generation` is still current.
    pub fn apply_find_in_thread_error_json(
        &self,
        generation: i64,
        message: String,
        cancelled: bool,
    ) -> Result<String, FfiConversationFindError> {
        let outcome = self.with_engine(|engine| {
            Ok(engine.apply_find_in_thread_error(generation, message, cancelled))
        })?;
        encode_envelope(outcome)
    }

    /// Advances the `find_in_thread` generation fence and returns the new active generation.
    pub fn cancel_find_in_thread(&self) -> Result<i64, FfiConversationFindError> {
        self.with_engine(|engine| Ok(engine.cancel_find_in_thread()))
    }

    /// Extracts a bounded snippet with UTF-16 highlight spans around the first match.
    pub fn extract_snippet_json(
        &self,
        text: String,
        query: String,
        radius_utf16: i32,
    ) -> Result<String, FfiConversationFindError> {
        encode_envelope(extract_snippet_with_highlights(&text, &query, radius_utf16))
    }

    /// Returns all non-overlapping UTF-16 highlight spans of `query` in `text`.
    pub fn find_utf16_highlights_json(
        &self,
        text: String,
        query: String,
    ) -> Result<String, FfiConversationFindError> {
        encode_envelope(find_utf16_highlight_spans(&text, &query))
    }

    /// Parses fractional or standard RFC 3339 / ISO-8601 timestamp into signed epoch milliseconds.
    pub fn parse_iso8601_timestamp_ms(&self, iso: String) -> Option<i64> {
        core_parse_iso8601_timestamp_ms(&iso)
    }

    /// Normalizes NewTask draft text, provider/model/effort options, and sticky-model fallback.
    /// Input: `VersionedEnvelope<NewTaskDraftNormalizeInput>`.
    /// Output: `VersionedEnvelope<NewTaskDraftNormalized>`.
    pub fn normalize_new_task_draft_json(
        &self,
        draft_envelope_json: String,
    ) -> Result<String, FfiConversationFindError> {
        let input: NewTaskDraftNormalizeInput = decode_envelope(&draft_envelope_json)?;
        encode_envelope(normalize_new_task_draft(&input))
    }

    /// Evaluates the NewTask composer send gate and visible block reason.
    /// Input: `VersionedEnvelope<NewTaskSendGateInput>`.
    /// Output: `VersionedEnvelope<NewTaskSendGate>`.
    pub fn resolve_new_task_send_gate_json(
        &self,
        gate_envelope_json: String,
    ) -> Result<String, FfiConversationFindError> {
        let input: NewTaskSendGateInput = decode_envelope(&gate_envelope_json)?;
        encode_envelope(resolve_new_task_send_gate(&input))
    }

    /// Projects multi-agent/subagent awareness badge, sheet rows, and background-work rollup.
    /// Input: `VersionedEnvelope<AgentAwarenessRequestPayload>`.
    /// Output: `VersionedEnvelope<AgentAwarenessRollup>`.
    pub fn project_agent_awareness_json(
        &self,
        request_envelope_json: String,
    ) -> Result<String, FfiConversationFindError> {
        let req: AgentAwarenessRequestPayload = decode_envelope(&request_envelope_json)?;
        let rollup = project_agent_awareness_rollup(
            &req.environment_id,
            &req.runs,
            &req.agents,
            &req.remote_host_envs,
            &req.background_items,
            &req.pr_watches,
            req.active_thread_busy,
            req.now_ms,
        );
        encode_envelope(rollup)
    }
}

/// Not called by an app today, so not exported.
impl ConversationFindHandle {
    /// Returns the current `find_in_thread` state in `VersionedEnvelope<FindInThreadState>`.
    pub fn find_in_thread_state_json(&self) -> Result<String, FfiConversationFindError> {
        let state = self.with_engine(|engine| Ok(engine.find_in_thread_state()))?;
        encode_envelope(state)
    }

    /// Opens the in-thread find bar and returns `VersionedEnvelope<InThreadFindSnapshot>`.
    pub fn open_find_json(
        &self,
        conversation_key: String,
        initial_query: Option<String>,
        start_entry_id: Option<String>,
    ) -> Result<String, FfiConversationFindError> {
        let snap = self.with_engine(|engine| {
            Ok(engine.open_find(conversation_key, initial_query, start_entry_id))
        })?;
        encode_envelope(snap)
    }

    /// Closes the in-thread find bar (optionally scoped to `conversation_key`).
    pub fn close_find_json(
        &self,
        conversation_key: Option<String>,
    ) -> Result<String, FfiConversationFindError> {
        let snap = self.with_engine(|engine| Ok(engine.close_find(conversation_key.as_deref())))?;
        encode_envelope(snap)
    }

    /// Updates the in-thread find query and returns `VersionedEnvelope<InThreadFindSnapshot>`.
    pub fn update_find_query_json(
        &self,
        query: String,
    ) -> Result<String, FfiConversationFindError> {
        let snap = self.with_engine(|engine| Ok(engine.update_find_query(query)))?;
        encode_envelope(snap)
    }

    /// Updates searchable conversation entries (`VersionedEnvelope<{ entries: [...] }>`).
    pub fn update_find_entries_json(
        &self,
        entries_envelope_json: String,
    ) -> Result<String, FfiConversationFindError> {
        let payload: EntriesPayload = decode_envelope(&entries_envelope_json)?;
        let snap = self.with_engine(|engine| Ok(engine.update_find_entries(payload.entries)))?;
        encode_envelope(snap)
    }

    /// Steps active match by signed `delta` (`+1` next, `-1` previous) with wrap-around.
    pub fn step_find_json(&self, delta: i32) -> Result<String, FfiConversationFindError> {
        let snap = self.with_engine(|engine| Ok(engine.step_find(delta)))?;
        encode_envelope(snap)
    }

    /// Explicitly selects match at signed 0-based `index`.
    pub fn select_find_match_json(&self, index: i32) -> Result<String, FfiConversationFindError> {
        let snap = self.with_engine(|engine| Ok(engine.select_find_match(index)))?;
        encode_envelope(snap)
    }

    /// Consumes the pending auto-reveal match once per settled query (`Option<ConversationFindMatch>`).
    pub fn consume_auto_reveal_json(&self) -> Result<String, FfiConversationFindError> {
        let reveal = self.with_engine(|engine| Ok(engine.consume_auto_reveal()))?;
        encode_envelope(reveal)
    }

    /// Returns the current in-thread find snapshot.
    pub fn in_thread_snapshot_json(&self) -> Result<String, FfiConversationFindError> {
        let snap = self.with_engine(|engine| Ok(engine.in_thread_snapshot()))?;
        encode_envelope(snap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::ClientFrame;
    use serde_json::{Value, json};

    #[test]
    fn handle_enforces_schema_version_and_fences_stale_history_responses() {
        let handle = ConversationFindHandle::new();
        assert_eq!(handle.schema_version(), 1);

        // Rejects unsupported schema version
        let bad = handle.begin_history_search_json(
            json!({
                "schemaVersion": 99,
                "payload": {
                    "reqId": "r1",
                    "clientRequestId": "c1",
                    "query": "hello"
                }
            })
            .to_string(),
            false,
        );
        assert_eq!(
            bad,
            Err(FfiConversationFindError::UnsupportedSchemaVersion { version: 99 })
        );

        // Accepts snake_case schema_version alias and emits canonical schemaVersion: 1
        let t1_raw = handle
            .begin_history_search_json(
                json!({
                    "schema_version": 1,
                    "payload": {
                        "reqId": "r1",
                        "clientRequestId": "c1",
                        "query": "alpha",
                        "scope": "all"
                    }
                })
                .to_string(),
                false,
            )
            .expect("ticket 1");
        let t1_env: Value = serde_json::from_str(&t1_raw).expect("valid json");
        assert_eq!(t1_env["schemaVersion"], 1);
        let gen1 = t1_env["payload"]["generation"].as_i64().expect("gen1");
        // Built wire frame validates strictly against goat2_contracts::ClientFrame
        let parsed_frame: ClientFrame =
            serde_json::from_value(t1_env["payload"]["frame"].clone()).expect("valid ClientFrame");
        assert!(matches!(parsed_frame, ClientFrame::SearchThreads { .. }));

        // Advance generation
        let t2_raw = handle
            .begin_history_search_json(
                json!({
                    "schemaVersion": 1,
                    "payload": {
                        "reqId": "r2",
                        "clientRequestId": "c2",
                        "query": "beta",
                        "scope": "all"
                    }
                })
                .to_string(),
                true,
            )
            .expect("ticket 2");
        let t2_env: Value = serde_json::from_str(&t2_raw).expect("valid json");
        let gen2 = t2_env["payload"]["generation"].as_i64().expect("gen2");
        assert!(gen2 > gen1);

        // Stale gen1 response is ignored
        let host_resp = json!({
            "searchThreads": {
                "matches": [{
                    "threadId": "t1",
                    "title": "Waiting thread",
                    "snippet": "beta hit",
                    "source": "user",
                    "kind": "user",
                    "status": "waiting",
                    "updatedAt": "2026-12-20T12:34:56.789Z",
                    "archived": false
                }],
                "total": 1,
                "hasMore": false,
                "truncated": false,
                "indexComplete": true
            }
        })
        .to_string();

        // Stale gen1 response is ignored (and camelCase envelope fields verified)
        let stale_raw = handle
            .apply_history_search_response_json(gen1, host_resp.clone(), None)
            .expect("stale ok");
        let stale_env: Value = serde_json::from_str(&stale_raw).expect("json");
        assert_eq!(stale_env["payload"]["outcome"], "stale_ignored");
        assert_eq!(stale_env["payload"]["expectedGeneration"], gen2);
        assert_eq!(stale_env["payload"]["receivedGeneration"], gen1);

        // Current gen2 response applies with filter + UTF-16 highlights + fractional timestamp
        let filter_json = json!({
            "schemaVersion": 1,
            "payload": {
                "ownedAgentsOnly": true,
                "waitingOnly": true,
                "highlightQuery": "beta"
            }
        })
        .to_string();
        let ok_raw = handle
            .apply_history_search_response_json(gen2, host_resp, Some(filter_json))
            .expect("apply ok");
        let ok_env: Value = serde_json::from_str(&ok_raw).expect("json");
        assert_eq!(ok_env["payload"]["outcome"], "applied");
        assert_eq!(
            ok_env["payload"]["result"]["hits"][0]["updatedAtMs"],
            1_797_770_096_789i64
        );
        assert_eq!(
            ok_env["payload"]["result"]["hits"][0]["snippetHighlights"][0]["lengthUtf16"],
            4
        );
    }

    #[test]
    fn handle_builds_find_in_thread_normalizes_new_task_and_projects_awareness() {
        let handle = ConversationFindHandle::new();

        // 1. Remote find_in_thread validates against ClientFrame::FindInThread
        let ft_raw = handle
            .begin_find_in_thread_json(
                json!({
                    "schemaVersion": 1,
                    "payload": {
                        "reqId": "rf-1",
                        "threadId": "goat2-remote:node-remote-1:thr-99",
                        "query": "deploy",
                        "machine": { "nodeId": "node-remote-1", "name": "Mac Mini" },
                        "includeInherited": true
                    }
                })
                .to_string(),
            )
            .expect("find_in_thread ticket");
        let ft_env: Value = serde_json::from_str(&ft_raw).expect("json");
        let frame: ClientFrame =
            serde_json::from_value(ft_env["payload"]["frame"].clone()).expect("valid FindInThread");
        assert!(matches!(frame, ClientFrame::FindInThread { .. }));

        // 2. ISO-8601 fractional timestamp helper
        assert_eq!(
            handle.parse_iso8601_timestamp_ms("2026-12-20T12:34:56.789Z".into()),
            Some(1_797_770_096_789)
        );

        // 3. NewTask draft normalizer + send gate
        let nt_raw = handle
            .normalize_new_task_draft_json(
                json!({
                    "schemaVersion": 1,
                    "payload": {
                        "draftId": "d1",
                        "text": "Ship it",
                        "revision": 1,
                        "modelContext": {
                            "catalogLoaded": true,
                            "providers": [{
                                "instanceId": "codex-1",
                                "driver": "codex",
                                "models": [{
                                    "slug": "gpt-5",
                                    "name": "GPT-5",
                                    "isDefault": true,
                                    "capabilities": {
                                        "supportsReasoningEffort": true,
                                        "supportedEfforts": ["low", "medium", "high"],
                                        "defaultEffort": "medium"
                                    }
                                }]
                            }]
                        }
                    }
                })
                .to_string(),
            )
            .expect("normalize draft");
        let nt_env: Value = serde_json::from_str(&nt_raw).expect("json");
        assert_eq!(nt_env["schemaVersion"], 1);
        assert_eq!(nt_env["payload"]["effectiveSelection"]["model"], "gpt-5");
        assert_eq!(nt_env["payload"]["effectiveSelection"]["effort"], "medium");

        // 4. Agent awareness rollup
        let aw_raw = handle
            .project_agent_awareness_json(
                json!({
                    "schemaVersion": 1,
                    "payload": {
                        "environmentId": "env-1",
                        "runs": [{ "id": "r1", "status": "running", "ordinal": 1, "startedAtMs": 1000 }],
                        "agents": [{
                            "id": "a1",
                            "threadId": "t1",
                            "runId": "r1",
                            "title": "Subagent: /root/lanes/checker",
                            "prompt": "check",
                            "status": "running",
                            "origin": "app_owned",
                            "childThreadId": "t-child",
                            "startedAtMs": 1000,
                            "updatedAtMs": 2000
                        }],
                        "backgroundItems": [{
                            "taskId": "sub-1",
                            "kind": "subagent",
                            "label": "Checker",
                            "childThreadId": "t-child",
                            "waiting": false
                        }],
                        "nowMs": 3500
                    }
                })
                .to_string(),
            )
            .expect("awareness rollup");
        let aw_env: Value = serde_json::from_str(&aw_raw).expect("json");
        assert_eq!(aw_env["payload"]["pill"]["label"], "1/1");
        assert_eq!(
            aw_env["payload"]["backgroundWork"]["capsuleLabel"],
            "Running · Checker"
        );
    }

    fn payload(raw: &str) -> Value {
        let env: Value = serde_json::from_str(raw).expect("json");
        env["payload"].clone()
    }

    fn begin(handle: &ConversationFindHandle) -> i64 {
        let ticket = handle
            .begin_history_search_json(
                json!({
                    "schemaVersion": 1,
                    "payload": { "reqId": "r", "clientRequestId": "c", "query": "alpha" }
                })
                .to_string(),
                true,
            )
            .expect("ticket");
        payload(&ticket)["generation"].as_i64().expect("generation")
    }

    #[test]
    fn history_search_failure_is_thrown_and_never_reads_as_empty_results() {
        let handle = ConversationFindHandle::new();

        // The host's own rejection reaches the caller and the state, code included.
        let generation = begin(&handle);
        let rejected = handle.apply_history_search_response_json(
            generation,
            json!({
                "type": "command_result",
                "reqId": "r",
                "ok": false,
                "error": { "code": "not_available", "message": "Search index is offline" }
            })
            .to_string(),
            None,
        );
        assert_eq!(
            rejected,
            Err(FfiConversationFindError::HostRejected {
                code: "not_available".into(),
                reason: "Search index is offline".into(),
            })
        );
        let failed = payload(&handle.history_state_json().expect("state"));
        assert_eq!(failed["status"], "failed");
        assert_eq!(failed["errorMessage"], "Search index is offline");
        assert_eq!(failed["errorCode"], "not_available");

        // A real empty answer is done, with no error.
        let generation = begin(&handle);
        handle
            .apply_history_search_response_json(
                generation,
                json!({ "searchThreads": { "matches": [], "total": 0 } }).to_string(),
                None,
            )
            .expect("empty result applies");
        let empty = payload(&handle.history_state_json().expect("state"));
        assert_eq!(empty["status"], "done");
        assert_eq!(empty["errorMessage"], Value::Null);
        assert_eq!(empty["errorCode"], Value::Null);
    }

    #[test]
    fn awareness_rows_and_fleet_send_gate_carry_child_kind() {
        let handle = ConversationFindHandle::new();
        let agent = |id: &str, kind: Option<&str>| {
            let mut value = json!({
                "id": id,
                "threadId": "t1",
                "status": "running",
                "origin": "app_owned",
                "childThreadId": format!("child-{id}"),
                "updatedAtMs": 2000
            });
            if let Some(kind) = kind {
                value["childKind"] = json!(kind);
            }
            value
        };
        let rollup = payload(
            &handle
                .project_agent_awareness_json(
                    json!({
                        "schemaVersion": 1,
                        "payload": {
                            "environmentId": "env-1",
                            "agents": [agent("a1", None), agent("a2", Some("subthread"))],
                            "nowMs": 3500
                        }
                    })
                    .to_string(),
                )
                .expect("rollup"),
        );
        assert_eq!(rollup["sheetRows"][0]["childKind"], "subagent");
        assert_eq!(rollup["sheetRows"][0]["model"]["title"], "Subagent");
        assert_eq!(rollup["sheetRows"][1]["childKind"], "subthread");
        assert_eq!(rollup["sheetRows"][1]["model"]["title"], "Subthread");

        let gate = payload(
            &handle
                .resolve_new_task_send_gate_json(
                    json!({
                        "schemaVersion": 1,
                        "payload": {
                            "draftId": "d1", "hasProject": true, "text": "Ship it",
                            "attachmentCount": 0, "failedAttachmentCount": 0,
                            "pendingFleetAttachmentCount": 0, "isFleetDraft": true,
                            "isCloneBlocking": false, "isSubmitting": false,
                            "isVoiceRecording": false, "isCheckingOut": false,
                            "hydrationFailed": false, "isEnvironmentConnected": false,
                            "canOperate": true, "workspaceMode": "local",
                            "isGitRepository": true, "hasEffectiveSelection": true,
                            "childKind": "subagent", "fleetMachineLabel": "Mac Mini"
                        }
                    })
                    .to_string(),
                )
                .expect("gate"),
        );
        assert_eq!(gate["allowed"], false);
        assert_eq!(
            gate["blockReason"],
            "Reconnect to start a subagent on Mac Mini."
        );
        assert_eq!(gate["blockCode"], "fleet_offline");
        assert_eq!(gate["childKind"], "subagent");
    }
}
