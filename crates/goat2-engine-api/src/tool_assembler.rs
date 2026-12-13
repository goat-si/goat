//! Final-only streaming tool-call admission gate and exact 2-way interruption triage.
//!
//! Streaming providers deliver tool arguments incrementally across `input_delta` frames.
//! [StreamingToolCallAssembler] buffers raw delta bytes without admitting or dispatching any
//! call during streaming, validates JSON syntax and required schema fields strictly at
//! `input_end` ([StreamingToolCallAssembler::finish_input]), and classifies every unfinished
//! call on transport drop, crash, cancel, or timeout into exact 2-way triage:
//!
//! - [ToolInterruptState::NotExecuted]: interrupted before `input_end` (with no contradictory
//!   journal evidence) or proven by the execution journal not yet dispatched -> safe for
//!   automatic retry.
//! - [ToolInterruptState::UnknownExecutionState]: already dispatched to the engine/tool host,
//!   or dispatch status cannot be proven -> **forbids automatic retry**, requiring explicit
//!   confirmation or re-observation.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Default per-call argument buffer cap (4 MiB).
pub const DEFAULT_MAX_BUFFERED_BYTES_PER_CALL: usize = 4 * 1024 * 1024;
/// Default aggregate argument buffer cap across all in-flight calls (16 MiB).
pub const DEFAULT_MAX_TOTAL_BUFFERED_BYTES: usize = 16 * 1024 * 1024;
/// Default maximum concurrent unfinished calls tracked by one assembler.
pub const DEFAULT_MAX_IN_FLIGHT_CALLS: usize = 256;
/// Default number of most recently settled call ids remembered to refuse replays.
pub const DEFAULT_MAX_REMEMBERED_CALLS: usize = 4096;
/// Longest accepted `call_id` or `tool_name`, in bytes.
pub const MAX_IDENTIFIER_BYTES: usize = 1024;

/// Exact 2-way interruption triage classification for an unfinished tool call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolInterruptState {
    /// Interrupted before `input_end` or proven by the durable journal not yet dispatched.
    /// Safe for automatic retry.
    NotExecuted,
    /// Dispatched to the engine/tool host (or dispatch status is unknown/unverifiable) so
    /// side effects cannot be ruled out. Automatic retry is strictly forbidden; requires
    /// explicit confirmation or re-observation.
    UnknownExecutionState,
}

impl ToolInterruptState {
    /// Returns `true` only when the call is proven not to have executed. To decide on a retry,
    /// use [ToolInterruptTriage::can_auto_retry]: it also refuses after a user cancel.
    pub const fn is_proven_not_executed(self) -> bool {
        matches!(self, Self::NotExecuted)
    }

    /// Returns `true` when auto-retry is forbidden and confirmation or re-observation is required.
    pub const fn requires_confirmation_or_reobservation(self) -> bool {
        matches!(self, Self::UnknownExecutionState)
    }
}

/// Why an unfinished tool call or pending command was interrupted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterruptReason {
    TransportDrop,
    ProcessCrash,
    UserCancel,
    Timeout,
}

/// What the durable execution journal knows about whether a call was dispatched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JournalDispatchStatus {
    /// Healthy journal explicitly proves this call was never dispatched.
    ProvenNotDispatched,
    /// No dispatch record was found, without positive proof of non-dispatch.
    NotFound,
    /// Journal could not be read or verified; callers must fail closed.
    Unavailable,
    /// Journal records that this call was dispatched.
    Dispatched,
    /// Journal records that this call already completed.
    Completed,
}

/// Read-only view of the durable dispatch journal consulted during interruption triage.
pub trait DispatchJournal {
    fn dispatch_status(&self, call_id: &str) -> JournalDispatchStatus;
}

/// JSON value kinds supported by [ToolInputSchema].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JsonFieldKind {
    Null,
    Boolean,
    Integer,
    Number,
    String,
    Array,
    Object,
}

impl JsonFieldKind {
    const fn bit(self) -> u8 {
        match self {
            Self::Null => 1 << 0,
            Self::Boolean => 1 << 1,
            Self::Integer => 1 << 2,
            Self::Number => 1 << 3,
            Self::String => 1 << 4,
            Self::Array => 1 << 5,
            Self::Object => 1 << 6,
        }
    }

    fn from_schema_name(name: &str) -> Option<Self> {
        match name {
            "null" => Some(Self::Null),
            "boolean" => Some(Self::Boolean),
            "integer" => Some(Self::Integer),
            "number" => Some(Self::Number),
            "string" => Some(Self::String),
            "array" => Some(Self::Array),
            "object" => Some(Self::Object),
            _ => None,
        }
    }

    fn matches(self, value: &Value) -> bool {
        match self {
            Self::Null => value.is_null(),
            Self::Boolean => value.is_boolean(),
            Self::Integer => value.as_i64().is_some() || value.as_u64().is_some(),
            Self::Number => value.is_number(),
            Self::String => value.is_string(),
            Self::Array => value.is_array(),
            Self::Object => value.is_object(),
        }
    }
}

/// Non-empty set of permitted [JsonFieldKind] values for a schema field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsonFieldTypes(u8);

impl JsonFieldTypes {
    /// Rejects every value (used when a property sub-schema is `false`).
    pub const NONE: Self = Self(0);

    pub const fn single(kind: JsonFieldKind) -> Self {
        Self(kind.bit())
    }

    pub fn from_kinds(kinds: impl IntoIterator<Item = JsonFieldKind>) -> Self {
        let mut mask = 0u8;
        for kind in kinds {
            mask |= kind.bit();
        }
        Self(mask)
    }

    pub fn matches(self, value: &Value) -> bool {
        const ALL: [JsonFieldKind; 7] = [
            JsonFieldKind::Null,
            JsonFieldKind::Boolean,
            JsonFieldKind::Integer,
            JsonFieldKind::Number,
            JsonFieldKind::String,
            JsonFieldKind::Array,
            JsonFieldKind::Object,
        ];
        ALL.iter()
            .any(|kind| (self.0 & kind.bit()) != 0 && kind.matches(value))
    }
}

/// Errors while parsing a JSON Schema into [ToolInputSchema].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ToolSchemaError {
    #[error("tool schema explicitly rejects all inputs")]
    RejectedSchema,
    #[error("invalid tool input schema: {0}")]
    InvalidSchema(String),
}

/// Schema requirements validated strictly at `input_end` before admission.
///
/// This is an admission check: an object root, the root `required` fields and the `type` of
/// top-level properties. It is not a full JSON Schema validator; the tool host still validates the
/// complete schema before it runs the tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolInputSchema {
    pub require_object: bool,
    pub required_fields: Vec<String>,
    pub field_types: BTreeMap<String, JsonFieldTypes>,
}

impl ToolInputSchema {
    /// Requires a JSON object root with no mandatory fields.
    pub fn any_object() -> Self {
        Self {
            require_object: true,
            required_fields: Vec::new(),
            field_types: BTreeMap::new(),
        }
    }

    /// Requires a JSON object root containing every listed field.
    pub fn object_with_required<I, S>(fields: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            require_object: true,
            required_fields: fields.into_iter().map(Into::into).collect(),
            field_types: BTreeMap::new(),
        }
    }

    /// Compiles a subset of JSON Schema (`type`, `required`, `properties`) fail-closed. Tool
    /// arguments must always be a JSON object; other keywords are left to the tool host.
    pub fn from_json_schema(schema: &Value) -> Result<Self, ToolSchemaError> {
        match schema {
            Value::Bool(false) => Err(ToolSchemaError::RejectedSchema),
            // Tool arguments are always a JSON object, whatever the schema root allows.
            Value::Bool(true) => Ok(Self::any_object()),
            Value::Object(map) => {
                if let Some(ty) = map.get("type") {
                    let parsed = parse_schema_types(ty)?;
                    if !parsed.matches(&Value::Object(serde_json::Map::new())) {
                        return Err(ToolSchemaError::InvalidSchema(
                            "root schema type does not accept object tool arguments".to_owned(),
                        ));
                    }
                }

                let mut required_fields = Vec::new();
                if let Some(req) = map.get("required") {
                    let Some(items) = req.as_array() else {
                        return Err(ToolSchemaError::InvalidSchema(
                            "`required` must be an array of field names".to_owned(),
                        ));
                    };
                    for item in items {
                        let Some(name) = item.as_str() else {
                            return Err(ToolSchemaError::InvalidSchema(
                                "`required` entries must be strings".to_owned(),
                            ));
                        };
                        if name.is_empty() {
                            return Err(ToolSchemaError::InvalidSchema(
                                "`required` entries must be non-empty".to_owned(),
                            ));
                        }
                        if !required_fields.iter().any(|existing| existing == name) {
                            required_fields.push(name.to_owned());
                        }
                    }
                }

                let mut field_types = BTreeMap::new();
                if let Some(props) = map.get("properties") {
                    let Some(props_map) = props.as_object() else {
                        return Err(ToolSchemaError::InvalidSchema(
                            "`properties` must be a JSON object".to_owned(),
                        ));
                    };
                    for (name, prop_schema) in props_map {
                        match prop_schema {
                            Value::Bool(true) => {}
                            Value::Bool(false) => {
                                field_types.insert(name.clone(), JsonFieldTypes::NONE);
                            }
                            Value::Object(prop_obj) => {
                                if let Some(ty) = prop_obj.get("type") {
                                    field_types.insert(name.clone(), parse_schema_types(ty)?);
                                }
                            }
                            _ => {
                                return Err(ToolSchemaError::InvalidSchema(format!(
                                    "property `{name}` schema must be an object or boolean"
                                )));
                            }
                        }
                    }
                }

                Ok(Self {
                    require_object: true,
                    required_fields,
                    field_types,
                })
            }
            _ => Err(ToolSchemaError::InvalidSchema(
                "schema root must be an object or boolean".to_owned(),
            )),
        }
    }

    fn validate(&self, call_id: &str, value: &Value) -> Result<(), ToolAssemblyError> {
        if self.require_object && !value.is_object() {
            return Err(ToolAssemblyError::ExpectedJsonObject {
                call_id: call_id.to_owned(),
            });
        }
        let Some(obj) = value.as_object() else {
            return Ok(());
        };
        let missing: Vec<String> = self
            .required_fields
            .iter()
            .filter(|field| !obj.contains_key(field.as_str()))
            .cloned()
            .collect();
        if !missing.is_empty() {
            return Err(ToolAssemblyError::MissingRequiredFields {
                call_id: call_id.to_owned(),
                missing,
            });
        }
        for (field, expected) in &self.field_types {
            if let Some(actual) = obj.get(field)
                && !expected.matches(actual)
            {
                return Err(ToolAssemblyError::FieldTypeMismatch {
                    call_id: call_id.to_owned(),
                    field: field.clone(),
                    expected: *expected,
                });
            }
        }
        Ok(())
    }
}

fn parse_schema_types(value: &Value) -> Result<JsonFieldTypes, ToolSchemaError> {
    match value {
        Value::String(name) => JsonFieldKind::from_schema_name(name)
            .map(JsonFieldTypes::single)
            .ok_or_else(|| {
                ToolSchemaError::InvalidSchema(format!("unsupported JSON schema type `{name}`"))
            }),
        Value::Array(items) if !items.is_empty() => {
            let mut kinds = Vec::with_capacity(items.len());
            for item in items {
                let Some(name) = item.as_str() else {
                    return Err(ToolSchemaError::InvalidSchema(
                        "`type` array entries must be strings".to_owned(),
                    ));
                };
                let kind = JsonFieldKind::from_schema_name(name).ok_or_else(|| {
                    ToolSchemaError::InvalidSchema(format!("unsupported JSON schema type `{name}`"))
                })?;
                kinds.push(kind);
            }
            Ok(JsonFieldTypes::from_kinds(kinds))
        }
        _ => Err(ToolSchemaError::InvalidSchema(
            "`type` must be a string or non-empty string array".to_owned(),
        )),
    }
}

/// Configuration limits for [StreamingToolCallAssembler].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AssemblerConfig {
    pub max_buffered_bytes_per_call: usize,
    pub max_total_buffered_bytes: usize,
    pub max_in_flight_calls: usize,
    /// Replay window: the most recently settled (rejected, completed or interrupted) call ids
    /// refused if they arrive again. It survives [StreamingToolCallAssembler::reset]; the oldest id
    /// is forgotten first, so a long turn never stops accepting calls. Values below 1 are treated
    /// as 1.
    pub max_remembered_calls: usize,
    pub allow_empty_as_empty_object: bool,
}

impl Default for AssemblerConfig {
    fn default() -> Self {
        Self {
            max_buffered_bytes_per_call: DEFAULT_MAX_BUFFERED_BYTES_PER_CALL,
            max_total_buffered_bytes: DEFAULT_MAX_TOTAL_BUFFERED_BYTES,
            max_in_flight_calls: DEFAULT_MAX_IN_FLIGHT_CALLS,
            max_remembered_calls: DEFAULT_MAX_REMEMBERED_CALLS,
            allow_empty_as_empty_object: true,
        }
    }
}

/// Validated, final-only tool call admitted at `input_end`.
#[derive(Clone, PartialEq)]
pub struct AdmittedToolCall {
    pub call_id: String,
    pub tool_name: String,
    pub arguments: Value,
    pub admission_seq: u64,
}

impl fmt::Debug for AdmittedToolCall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AdmittedToolCall")
            .field("call_id", &self.call_id)
            .field("tool_name", &self.tool_name)
            .field("arguments", &"<redacted>")
            .field("admission_seq", &self.admission_seq)
            .finish()
    }
}

/// Per-call result of interrupting an assembler.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolInterruptTriage {
    pub call_id: String,
    pub tool_name: String,
    pub state: ToolInterruptState,
    pub reason: InterruptReason,
    pub journal_status: JournalDispatchStatus,
    pub registration_seq: u64,
    pub admission_seq: Option<u64>,
}

impl ToolInterruptTriage {
    /// Whether the host may retry this call on its own: proven not executed, and not stopped by
    /// the user.
    pub fn can_auto_retry(&self) -> bool {
        self.state.is_proven_not_executed() && self.reason != InterruptReason::UserCancel
    }
}

/// Value-free category of a JSON parse failure (never includes raw input text).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JsonErrorCategory {
    Io,
    Syntax,
    Data,
    Eof,
}

impl From<serde_json::error::Category> for JsonErrorCategory {
    fn from(cat: serde_json::error::Category) -> Self {
        match cat {
            serde_json::error::Category::Io => Self::Io,
            serde_json::error::Category::Syntax => Self::Syntax,
            serde_json::error::Category::Data => Self::Data,
            serde_json::error::Category::Eof => Self::Eof,
        }
    }
}

/// Errors produced by [StreamingToolCallAssembler]. Never embeds raw tool input bytes.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ToolAssemblyError {
    #[error("invalid {field}: must be non-empty, at most 1024 bytes, without NUL bytes")]
    InvalidIdentifier { field: &'static str },
    #[error("assembler is interrupted ({reason:?}) and rejects further calls until reset")]
    Interrupted { reason: InterruptReason },
    #[error("duplicate tool call id `{call_id}`")]
    DuplicateCallId { call_id: String },
    #[error("unknown tool call id `{call_id}`")]
    UnknownCall { call_id: String },
    #[error("in-flight tool call limit ({limit}) exceeded")]
    InFlightLimitExceeded { limit: usize },
    #[error("{count} tool call(s) are not settled; complete or interrupt them before reset")]
    UnsettledCalls { count: usize },
    #[error("tool call `{call_id}` buffered input exceeded limit ({limit} bytes)")]
    BufferLimitExceeded { call_id: String, limit: usize },
    #[error("aggregate buffered tool input exceeded limit ({limit} bytes)")]
    TotalBufferLimitExceeded { limit: usize },
    #[error("tool call `{call_id}` is not yet admitted (input_end has not succeeded)")]
    NotYetAdmitted { call_id: String },
    #[error("tool call `{call_id}` is not dispatched")]
    NotDispatched { call_id: String },
    #[error("tool call `{call_id}` was already admitted")]
    AlreadyAdmitted { call_id: String },
    #[error("tool call `{call_id}` was already dispatched")]
    AlreadyDispatched { call_id: String },
    #[error("tool call `{call_id}` was already rejected")]
    AlreadyRejected { call_id: String },
    #[error("tool call `{call_id}` was already completed")]
    AlreadyCompleted { call_id: String },
    #[error("tool call `{call_id}` was already interrupted")]
    AlreadyInterrupted { call_id: String },
    #[error("tool call `{call_id}` input is invalid JSON ({category:?} at {line}:{column})")]
    InvalidJson {
        call_id: String,
        line: usize,
        column: usize,
        category: JsonErrorCategory,
    },
    #[error("tool call `{call_id}` input must be a JSON object")]
    ExpectedJsonObject { call_id: String },
    #[error("tool call `{call_id}` is missing required fields: {}", missing.join(", "))]
    MissingRequiredFields {
        call_id: String,
        missing: Vec<String>,
    },
    #[error("tool call `{call_id}` field `{field}` did not match expected schema type")]
    FieldTypeMismatch {
        call_id: String,
        field: String,
        expected: JsonFieldTypes,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TerminalState {
    Rejected,
    Completed,
    Interrupted,
}

enum CallPhase {
    Buffering {
        buffer: Vec<u8>,
        schema: ToolInputSchema,
    },
    Admitted {
        admission_seq: u64,
    },
    Dispatched {
        admission_seq: u64,
    },
}

struct CallEntry {
    tool_name: String,
    registration_seq: u64,
    phase: CallPhase,
}

/// Buffers streaming tool-call input deltas and enforces final-only admission at `input_end`.
pub struct StreamingToolCallAssembler {
    config: AssemblerConfig,
    active: HashMap<String, CallEntry>,
    tombstones: HashMap<String, TerminalState>,
    tombstone_order: VecDeque<String>,
    total_buffered_bytes: usize,
    next_registration_seq: u64,
    next_admission_seq: u64,
    interrupted: Option<InterruptReason>,
}

impl Default for StreamingToolCallAssembler {
    fn default() -> Self {
        Self::new(AssemblerConfig::default())
    }
}

impl fmt::Debug for StreamingToolCallAssembler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamingToolCallAssembler")
            .field("active_calls", &self.active.len())
            .field("tombstones", &self.tombstones.len())
            .field("total_buffered_bytes", &self.total_buffered_bytes)
            .field("interrupted", &self.interrupted)
            .finish()
    }
}

impl StreamingToolCallAssembler {
    pub fn new(config: AssemblerConfig) -> Self {
        Self {
            config,
            active: HashMap::new(),
            tombstones: HashMap::new(),
            tombstone_order: VecDeque::new(),
            total_buffered_bytes: 0,
            next_registration_seq: 0,
            next_admission_seq: 0,
            interrupted: None,
        }
    }

    /// Number of unfinished calls currently tracked (buffering, admitted, or dispatched).
    pub fn active_len(&self) -> usize {
        self.active.len()
    }

    /// Total argument bytes currently buffered across all buffering calls.
    pub fn total_buffered_bytes(&self) -> usize {
        self.total_buffered_bytes
    }

    /// Whether the assembler has latched an interruption.
    pub fn interrupted_reason(&self) -> Option<InterruptReason> {
        self.interrupted
    }

    /// Releases the interruption latch so the same stream can continue after a reconnect.
    ///
    /// Refuses while any call is unsettled (buffering, admitted or dispatched): those must be
    /// completed or triaged by [Self::interrupt] first, so none is dropped silently. The replay
    /// window is kept, so a call settled before the reset is refused if the provider replays it.
    /// Use a new assembler for a new turn whose call ids may start over.
    pub fn reset(&mut self) -> Result<(), ToolAssemblyError> {
        if !self.active.is_empty() {
            return Err(ToolAssemblyError::UnsettledCalls {
                count: self.active.len(),
            });
        }
        self.total_buffered_bytes = 0;
        self.interrupted = None;
        Ok(())
    }

    /// Registers a new streaming tool call in `Buffering` phase.
    pub fn begin_call(
        &mut self,
        call_id: impl Into<String>,
        tool_name: impl Into<String>,
        schema: ToolInputSchema,
    ) -> Result<(), ToolAssemblyError> {
        self.ensure_not_interrupted()?;
        let call_id = call_id.into();
        let tool_name = tool_name.into();
        validate_identifier("call_id", &call_id)?;
        validate_identifier("tool_name", &tool_name)?;

        if self.active.contains_key(&call_id) || self.tombstones.contains_key(&call_id) {
            return Err(ToolAssemblyError::DuplicateCallId { call_id });
        }
        if self.active.len() >= self.config.max_in_flight_calls {
            return Err(ToolAssemblyError::InFlightLimitExceeded {
                limit: self.config.max_in_flight_calls,
            });
        }

        let registration_seq = self.next_registration_seq;
        self.next_registration_seq = self.next_registration_seq.saturating_add(1);
        self.active.insert(
            call_id,
            CallEntry {
                tool_name,
                registration_seq,
                phase: CallPhase::Buffering {
                    buffer: Vec::new(),
                    schema,
                },
            },
        );
        Ok(())
    }

    /// Buffers a UTF-8 `input_delta` chunk. Never admits or dispatches a tool call.
    pub fn push_input_delta(
        &mut self,
        call_id: &str,
        chunk: &str,
    ) -> Result<usize, ToolAssemblyError> {
        self.push_input_delta_bytes(call_id, chunk.as_bytes())
    }

    /// Buffers raw `input_delta` bytes (preserving multi-byte UTF-8 sequences split across chunks).
    /// Never admits or dispatches a tool call.
    pub fn push_input_delta_bytes(
        &mut self,
        call_id: &str,
        chunk: &[u8],
    ) -> Result<usize, ToolAssemblyError> {
        self.ensure_not_interrupted()?;
        if let Some(err) = self.tombstone_error(call_id) {
            return Err(err);
        }
        let Some(entry) = self.active.get_mut(call_id) else {
            return Err(ToolAssemblyError::UnknownCall {
                call_id: call_id.to_owned(),
            });
        };

        let (current_len, next_call_len, next_total) = match &entry.phase {
            CallPhase::Buffering { buffer, .. } => {
                let current_len = buffer.len();
                let next_call_len = current_len.checked_add(chunk.len());
                let next_total = self.total_buffered_bytes.checked_add(chunk.len());
                (current_len, next_call_len, next_total)
            }
            CallPhase::Admitted { .. } => {
                return Err(ToolAssemblyError::AlreadyAdmitted {
                    call_id: call_id.to_owned(),
                });
            }
            CallPhase::Dispatched { .. } => {
                return Err(ToolAssemblyError::AlreadyDispatched {
                    call_id: call_id.to_owned(),
                });
            }
        };

        let Some(next_call_len) = next_call_len else {
            self.reject_buffering(call_id, current_len);
            return Err(ToolAssemblyError::BufferLimitExceeded {
                call_id: call_id.to_owned(),
                limit: self.config.max_buffered_bytes_per_call,
            });
        };
        if next_call_len > self.config.max_buffered_bytes_per_call {
            self.reject_buffering(call_id, current_len);
            return Err(ToolAssemblyError::BufferLimitExceeded {
                call_id: call_id.to_owned(),
                limit: self.config.max_buffered_bytes_per_call,
            });
        }
        let Some(next_total) = next_total else {
            self.reject_buffering(call_id, current_len);
            return Err(ToolAssemblyError::TotalBufferLimitExceeded {
                limit: self.config.max_total_buffered_bytes,
            });
        };
        if next_total > self.config.max_total_buffered_bytes {
            self.reject_buffering(call_id, current_len);
            return Err(ToolAssemblyError::TotalBufferLimitExceeded {
                limit: self.config.max_total_buffered_bytes,
            });
        }

        if let Some(entry) = self.active.get_mut(call_id)
            && let CallPhase::Buffering { buffer, .. } = &mut entry.phase
        {
            buffer.extend_from_slice(chunk);
            self.total_buffered_bytes = next_total;
            return Ok(buffer.len());
        }
        Err(ToolAssemblyError::UnknownCall {
            call_id: call_id.to_owned(),
        })
    }

    /// Final-only admission gate invoked strictly at `input_end`.
    ///
    /// Parses the complete buffered bytes as JSON, validates against the call's [ToolInputSchema],
    /// and admits the call for execution only if both succeed.
    pub fn finish_input(&mut self, call_id: &str) -> Result<AdmittedToolCall, ToolAssemblyError> {
        self.ensure_not_interrupted()?;
        if let Some(err) = self.tombstone_error(call_id) {
            return Err(err);
        }
        match self.active.get(call_id).map(|entry| &entry.phase) {
            None => {
                return Err(ToolAssemblyError::UnknownCall {
                    call_id: call_id.to_owned(),
                });
            }
            Some(CallPhase::Admitted { .. }) => {
                return Err(ToolAssemblyError::AlreadyAdmitted {
                    call_id: call_id.to_owned(),
                });
            }
            Some(CallPhase::Dispatched { .. }) => {
                return Err(ToolAssemblyError::AlreadyDispatched {
                    call_id: call_id.to_owned(),
                });
            }
            Some(CallPhase::Buffering { .. }) => {}
        }

        let Some(mut entry) = self.active.remove(call_id) else {
            return Err(ToolAssemblyError::UnknownCall {
                call_id: call_id.to_owned(),
            });
        };

        let (buffer, schema) = match entry.phase {
            CallPhase::Buffering { buffer, schema } => (buffer, schema),
            // Unreachable due to state match above; re-insert defensively.
            other => {
                entry.phase = other;
                self.active.insert(call_id.to_owned(), entry);
                return Err(ToolAssemblyError::AlreadyAdmitted {
                    call_id: call_id.to_owned(),
                });
            }
        };
        self.total_buffered_bytes = self.total_buffered_bytes.saturating_sub(buffer.len());

        let parsed = if buffer.is_empty() && self.config.allow_empty_as_empty_object {
            Value::Object(serde_json::Map::new())
        } else {
            match serde_json::from_slice::<Value>(&buffer) {
                Ok(value) => value,
                Err(err) => {
                    self.remember_terminal(call_id, TerminalState::Rejected);
                    return Err(ToolAssemblyError::InvalidJson {
                        call_id: call_id.to_owned(),
                        line: err.line(),
                        column: err.column(),
                        category: err.classify().into(),
                    });
                }
            }
        };

        if let Err(err) = schema.validate(call_id, &parsed) {
            self.remember_terminal(call_id, TerminalState::Rejected);
            return Err(err);
        }

        let admission_seq = self.next_admission_seq;
        self.next_admission_seq = self.next_admission_seq.saturating_add(1);
        let tool_name = entry.tool_name.clone();
        entry.phase = CallPhase::Admitted { admission_seq };
        self.active.insert(call_id.to_owned(), entry);

        Ok(AdmittedToolCall {
            call_id: call_id.to_owned(),
            tool_name,
            arguments: parsed,
            admission_seq,
        })
    }

    /// Marks an admitted tool call as dispatched to the engine/tool host.
    /// Strictly refuses any call still in `Buffering` phase.
    pub fn mark_dispatched(&mut self, call_id: &str) -> Result<(), ToolAssemblyError> {
        self.ensure_not_interrupted()?;
        if let Some(err) = self.tombstone_error(call_id) {
            return Err(err);
        }
        let Some(entry) = self.active.get_mut(call_id) else {
            return Err(ToolAssemblyError::UnknownCall {
                call_id: call_id.to_owned(),
            });
        };
        match entry.phase {
            CallPhase::Buffering { .. } => Err(ToolAssemblyError::NotYetAdmitted {
                call_id: call_id.to_owned(),
            }),
            CallPhase::Admitted { admission_seq } => {
                entry.phase = CallPhase::Dispatched { admission_seq };
                Ok(())
            }
            CallPhase::Dispatched { .. } => Err(ToolAssemblyError::AlreadyDispatched {
                call_id: call_id.to_owned(),
            }),
        }
    }

    /// Marks a dispatched tool call as completed and tombstones its id against replay.
    pub fn mark_completed(&mut self, call_id: &str) -> Result<(), ToolAssemblyError> {
        if let Some(err) = self.tombstone_error(call_id) {
            return Err(err);
        }
        match self.active.get(call_id).map(|entry| &entry.phase) {
            None => Err(ToolAssemblyError::UnknownCall {
                call_id: call_id.to_owned(),
            }),
            Some(CallPhase::Buffering { .. } | CallPhase::Admitted { .. }) => {
                Err(ToolAssemblyError::NotDispatched {
                    call_id: call_id.to_owned(),
                })
            }
            Some(CallPhase::Dispatched { .. }) => {
                self.active.remove(call_id);
                self.remember_terminal(call_id, TerminalState::Completed);
                Ok(())
            }
        }
    }

    /// Classifies every unfinished tool call into exact 2-way triage on interruption and latches
    /// the assembler interrupted until [Self::reset].
    pub fn interrupt(
        &mut self,
        reason: InterruptReason,
        journal: &dyn DispatchJournal,
    ) -> Vec<ToolInterruptTriage> {
        if self.interrupted.is_some() {
            return Vec::new();
        }
        self.interrupted = Some(reason);
        self.total_buffered_bytes = 0;

        let drained: Vec<(String, CallEntry)> = self.active.drain().collect();
        let mut results = Vec::with_capacity(drained.len());

        for (call_id, entry) in drained {
            let journal_status = journal.dispatch_status(&call_id);
            let (admission_seq, state) = match entry.phase {
                CallPhase::Buffering { .. } => {
                    let state = match journal_status {
                        JournalDispatchStatus::ProvenNotDispatched
                        | JournalDispatchStatus::NotFound => ToolInterruptState::NotExecuted,
                        JournalDispatchStatus::Unavailable
                        | JournalDispatchStatus::Dispatched
                        | JournalDispatchStatus::Completed => {
                            ToolInterruptState::UnknownExecutionState
                        }
                    };
                    (None, state)
                }
                CallPhase::Admitted { admission_seq } => {
                    let state = match journal_status {
                        JournalDispatchStatus::ProvenNotDispatched => {
                            ToolInterruptState::NotExecuted
                        }
                        JournalDispatchStatus::NotFound
                        | JournalDispatchStatus::Unavailable
                        | JournalDispatchStatus::Dispatched
                        | JournalDispatchStatus::Completed => {
                            ToolInterruptState::UnknownExecutionState
                        }
                    };
                    (Some(admission_seq), state)
                }
                CallPhase::Dispatched { admission_seq } => {
                    // Already dispatched to engine/tool host: ALWAYS forbid auto-retry.
                    (
                        Some(admission_seq),
                        ToolInterruptState::UnknownExecutionState,
                    )
                }
            };

            self.remember_terminal(&call_id, TerminalState::Interrupted);
            results.push(ToolInterruptTriage {
                call_id,
                tool_name: entry.tool_name,
                state,
                reason,
                journal_status,
                registration_seq: entry.registration_seq,
                admission_seq,
            });
        }

        results.sort_by(|a, b| {
            a.registration_seq
                .cmp(&b.registration_seq)
                .then_with(|| a.call_id.cmp(&b.call_id))
        });
        results
    }

    fn ensure_not_interrupted(&self) -> Result<(), ToolAssemblyError> {
        if let Some(reason) = self.interrupted {
            return Err(ToolAssemblyError::Interrupted { reason });
        }
        Ok(())
    }

    fn tombstone_error(&self, call_id: &str) -> Option<ToolAssemblyError> {
        self.tombstones.get(call_id).map(|state| match state {
            TerminalState::Rejected => ToolAssemblyError::AlreadyRejected {
                call_id: call_id.to_owned(),
            },
            TerminalState::Completed => ToolAssemblyError::AlreadyCompleted {
                call_id: call_id.to_owned(),
            },
            TerminalState::Interrupted => ToolAssemblyError::AlreadyInterrupted {
                call_id: call_id.to_owned(),
            },
        })
    }

    fn reject_buffering(&mut self, call_id: &str, freed_bytes: usize) {
        self.active.remove(call_id);
        self.total_buffered_bytes = self.total_buffered_bytes.saturating_sub(freed_bytes);
        self.remember_terminal(call_id, TerminalState::Rejected);
    }

    /// Records a settled id in the bounded replay window, forgetting the oldest beyond the cap.
    fn remember_terminal(&mut self, call_id: &str, state: TerminalState) {
        if self.tombstones.insert(call_id.to_owned(), state).is_none() {
            self.tombstone_order.push_back(call_id.to_owned());
        }
        while self.tombstone_order.len() > self.config.max_remembered_calls.max(1) {
            if let Some(oldest) = self.tombstone_order.pop_front() {
                self.tombstones.remove(&oldest);
            }
        }
    }
}

fn validate_identifier(field: &'static str, value: &str) -> Result<(), ToolAssemblyError> {
    if value.trim().is_empty() || value.len() > MAX_IDENTIFIER_BYTES || value.contains('\0') {
        return Err(ToolAssemblyError::InvalidIdentifier { field });
    }
    Ok(())
}
