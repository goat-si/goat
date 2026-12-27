//! Turn item body wire variants.

use super::*;

/// The `type`-tagged part of a [TurnItem].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum TurnItemBody {
    UserMessage {
        created_by: Actor,
        creation_source: CreationSource,
        message_id: MessageId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        sender_thread_id: Option<ThreadId>,
        input_intent: UserMessageInputIntent,
        text: String,
        attachments: Vec<ChatAttachment>,
    },
    AssistantMessage {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        phase: Option<AssistantMessagePhase>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        delivery: Option<AssistantDelivery>,
        message_id: MessageId,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        attachments: Option<Vec<ChatAttachment>>,
        streaming: bool,
    },
    Reasoning {
        text: String,
        streaming: bool,
    },
    ProposedPlan {
        plan_id: PlanId,
        markdown: String,
        streaming: bool,
    },
    TodoList {
        plan_id: PlanId,
        steps: Vec<PlanStep>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        explanation: Option<String>,
    },
    UserInputRequest {
        request_id: RequestId,
        questions: Vec<UserInputQuestion>,
        /// Durable producer evidence that every source question had text and the request was not
        /// made by a provider-native subagent. Absent/false fails closed during host recovery.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        restart_message_eligible: Option<bool>,
    },
    ApprovalRequest {
        request_id: RequestId,
        request_kind: ProviderRequestKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        prompt: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        reason: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        options: Option<Vec<ApprovalOption>>,
        /// `prompt` and `reason` are the whole action the person is asked about: nothing else would run or be
        /// allowed. Only then may a surface that shows just this text approve it. Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        exact: bool,
    },
    FileChange {
        file_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        additions: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        deletions: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        diff_str: Option<String>,
        /// This edit alone as a git-style patch. Omitted from the log; read it from the engine.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        patch: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        patch_omitted: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        changes: Option<Vec<FileChangeDetail>>,
    },
    CommandExecution {
        input: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        command_actions: Option<Vec<CommandAction>>,
        /// Omitted from the log line (`outputOmitted: true`): the host keeps it, redacted and capped
        /// to its end, in the item's blob (`ItemCompleted.blob`), and `get_turn_item` returns it; older lines
        /// have no blob and only the engine can re-read it. An empty output stays on the line.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        output: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        output_omitted: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        output_indicates_failure: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        exit_code: Option<i32>,
    },
    WebSearch {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        patterns: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        results: Option<Vec<WebSearchResult>>,
    },
    /// Part 3: a file search by the engine (v1 `file_search`).
    FileSearch {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        pattern: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        results: Option<Vec<FileSearchResult>>,
    },
    /// Part 3: a turn checkpoint and the files it changed (v1 `checkpoint`).
    Checkpoint {
        checkpoint_id: CheckpointId,
        scope_id: CheckpointScopeId,
        files: Vec<CheckpointFileSummary>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        files_total: Option<CheckpointFileTotals>,
    },
    /// Part 3: this thread started another thread (v1 `thread_created`).
    ThreadCreated {
        target_thread_id: ThreadId,
        target_run_id: Option<RunId>,
        target_provider_instance_id: ProviderInstanceId,
        target_model: String,
        /// GOAT 2: the machine the thread was started on when it is another machine (a remote
        /// `thread.launch`): its R-E device id and name, the same [crate::MachineRef] as
        /// `ThreadCard.machine` and `set_machine_interest`. Absent for a launch on this machine and
        /// on lines written before it existed (v1 kept one connection per environment and needed none).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::MachineRef")]
        target_machine: Option<crate::MachineRef>,
        /// GOAT 2: that machine's Pen 2 node id (the launch result's `peerNodeId`).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 256))]
        target_peer_node_id: Option<String>,
    },
    /// MCP and dynamic tool calls.
    DynamicTool {
        tool_name: Option<String>,
        input: serde_json::Value,
        /// Absent when there is no output; an explicit `null` output is kept as `null`. Otherwise
        /// omitted from the log line like `command_execution`'s output and kept in the item's blob.
        #[serde(
            default,
            deserialize_with = "crate::serde_util::present_value",
            skip_serializing_if = "Option::is_none"
        )]
        #[ts(optional)]
        output: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        output_omitted: Option<bool>,
        /// A muted one-line outcome for the row; display only.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        tool_summary: Option<String>,
        /// Compact metadata from the output (v1 `CompactToolOutput`): kept when the output itself is
        /// omitted, so html-render and McpApp rows survive. Never the output, arguments or secrets.
        /// Absent or an object of at most 8192 bytes as compact JSON (serde, on read and write; JSON
        /// Schema cannot count bytes, so the schema does not carry that bound).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::tool_output_meta::read_output_meta",
            serialize_with = "crate::tool_output_meta::write_output_meta"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::tool_output_meta::CompactToolOutput")]
        output_meta: Option<Box<crate::tool_output_meta::CompactToolOutput>>,
    },
    Compaction {
        driver: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        summary: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[serde(with = "crate::serde_util::safe_u64_opt")]
        #[schemars(with = "Option<u64>")]
        #[ts(as = "Option<u64>")]
        before_token_count: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[serde(with = "crate::serde_util::safe_u64_opt")]
        #[schemars(with = "Option<u64>")]
        #[ts(as = "Option<u64>")]
        after_token_count: Option<u64>,
    },
    /// A started thread moved to another provider instance (G16; v1 `handoff`,
    /// orchestrationV2.ts:1623-1641 @ 916b5ccc1b2). Written in the first run on the new instance,
    /// before that run's input reaches the engine: live with `handoffStatus` `pending` while the
    /// host delivers the context, then `item.completed` with `ready`, or `failed` when delivery
    /// failed and the run goes on without it. The move itself is the `provider.switched` event
    /// with the same
    /// `contextHandoffId`; a failed handoff does not undo it. v1's provider thread ids are left
    /// out: GOAT 2 has none, and the move clears the card's engine ref instead.
    Handoff {
        context_handoff_id: crate::ids::ContextHandoffId,
        /// The instances the context came from (the host writes one).
        from_provider_instance_ids: Vec<ProviderInstanceId>,
        to_provider_instance_id: ProviderInstanceId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        from_model_selections: Option<Vec<crate::model::ModelSelection>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        to_model: Option<String>,
        strategy: HandoffStrategy,
        /// The runs the context covers; absent when it covers none (`manual_context`). Absent
        /// only; null is invalid.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "CoveredRunOrdinals")]
        covered_run_ordinals: Option<CoveredRunOrdinals>,
        /// The context the new instance was given, when the strategy made one. The host builds it
        /// from the log and passes it through the same redaction as every other item (the
        /// session-token and private-home rule and the credential ruleset, P3-V's secret values):
        /// it never carries a raw secret from the old session.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        summary: Option<String>,
        /// Named apart from the item's own `status`, which shares the flattened object (as
        /// `screen_cell`'s `cellStatus`).
        handoff_status: HandoffStatus,
    },
    SystemNotice {
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        severity: Option<NoticeSeverity>,
    },
    Error {
        failure: ProviderFailure,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        retry: Option<ProviderRetry>,
    },
    /// An engine-native subagent (Codex collab agent). GOAT worker threads use `child.*` events.
    /// Prompt and progress are unbounded; a `get_turn_item` answer exceeding
    /// [crate::limits::HOST_FRAME_MAX_BYTES] is refused whole by the host backstop (C5-28).
    Subagent {
        subagent_id: String,
        origin: SubagentOrigin,
        driver: String,
        provider_instance_id: String,
        child_thread_id: Option<ThreadId>,
        /// Engine child session, when available.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "crate::subagent_activity::child_id"
        )]
        #[ts(optional, as = "Option<String>")]
        #[schemars(
            with = "String",
            length(min = 1, max = 256),
            regex(
                pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]*\S[^\x00-\x1f\x7f-\x9f\u2028\u2029]*$"
            )
        )]
        child_session_id: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "crate::subagent_activity::model"
        )]
        #[ts(optional, as = "Option<String>")]
        #[schemars(
            with = "String",
            length(min = 1, max = 200),
            regex(
                pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]*\S[^\x00-\x1f\x7f-\x9f\u2028\u2029]*$"
            )
        )]
        model: Option<String>,
        /// Elapsed time from the first to the last transcript step.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "crate::subagent_activity::duration"
        )]
        #[ts(optional, as = "Option<u64>")]
        #[schemars(with = "u64")]
        duration_ms: Option<u64>,
        prompt: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        progress: Option<String>,
        result: Option<String>,
        /// The workflow this task ran, with its phases and agents. Absent for a plain subagent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional, as = "Option<crate::WorkflowRunSnapshot>")]
        #[schemars(with = "Option<crate::WorkflowRunSnapshot>")]
        workflow: Option<Box<crate::WorkflowRunSnapshot>>,
    },
    /// One finished `screen_run` cell (Part 3, P3-S): outcome, a fixed action kind, the browser
    /// engine it used and up to 4 thumbnails by attachment id. No source, typed values, evidence,
    /// window title, URL or free-form summary.
    ScreenCell {
        /// The cell's outcome. Named apart from the item's own `status`, which shares the object.
        cell_status: crate::screen::ScreenRunStatus,
        action: crate::screen::ScreenCellActionKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        engine: Option<crate::screen::BrowserEngine>,
        /// Why `engine` was picked and every engine tried before it (the engine pill's details).
        /// Host-written from a fixed vocabulary: never a URL or page text. Absent on older rows.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        engine_choice: Option<crate::screen::EngineChoice>,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64")]
        duration_ms: u64,
        #[serde(
            deserialize_with = "crate::screen::screen_cell_images",
            serialize_with = "crate::screen::write_screen_cell_images"
        )]
        #[schemars(length(max = 4))]
        images: Vec<crate::screen::ScreenCellImageRef>,
    },
    /// A redacted rendered preparation log, bounded in UTF-16 units like v1.
    WorkspacePreparation {
        #[serde(with = "preparation_error")]
        #[ts(as = "String")]
        #[schemars(with = "String", length(max = 2000))]
        error: String,
        /// False only for invalid input; a retry does not send a new message.
        can_retry: bool,
        #[serde(with = "preparation_log")]
        #[ts(as = "Option<String>")]
        #[schemars(schema_with = "preparation_log_schema")]
        log: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "PreparationFailureReason")]
        reason: Option<PreparationFailureReason>,
        /// Present when the effective setup script (reason `setup_script`) or the repository's
        /// `post-checkout` hook (reason `worktree_hook`) requires a person's approval.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "SetupScriptApproval")]
        setup_script_approval: Option<SetupScriptApproval>,
    },
    /// An item from a newer host, preserved as the same JSON value within GOAT 2's wire
    /// number rules (safe integers and f64 decimals); key order may change.
    /// Retained for replay, never admitted on append.
    #[serde(untagged)]
    Unknown(TurnItemBodyUnknown),
}

/// Unrecognised item tag and its uninterpreted JSON fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[schemars(transform = unknown_item_schema)]
pub struct TurnItemBodyUnknown {
    #[serde(rename = "type")]
    #[ts(
        rename = "type",
        type = "string & { readonly __unknownTurnItemBody: unique symbol }"
    )]
    pub kind: String,
    #[serde(flatten)]
    pub fields: std::collections::BTreeMap<String, serde_json::Value>,
}

fn unknown_item_schema(schema: &mut schemars::Schema) {
    if let Some(properties) = schema.get_mut("properties").and_then(|p| p.as_object_mut()) {
        properties.insert("type".into(), serde_json::json!({"type":"string", "not":{"enum":["user_message", "assistant_message", "reasoning", "proposed_plan", "todo_list", "user_input_request", "approval_request", "file_change", "command_execution", "web_search", "file_search", "checkpoint", "thread_created", "dynamic_tool", "compaction", "handoff", "system_notice", "error", "subagent", "workspace_preparation", "screen_cell"]}}));
    }
}

impl<'de> Deserialize<'de> for TurnItemBodyUnknown {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut value = serde_json::Map::<String, serde_json::Value>::deserialize(d)?;
        let kind = value
            .remove("type")
            .and_then(|v| v.as_str().map(str::to_owned))
            .ok_or_else(|| serde::de::Error::custom("invalid item body"))?;
        if matches!(
            kind.as_str(),
            "user_message"
                | "assistant_message"
                | "reasoning"
                | "proposed_plan"
                | "todo_list"
                | "user_input_request"
                | "approval_request"
                | "file_change"
                | "command_execution"
                | "web_search"
                | "file_search"
                | "checkpoint"
                | "thread_created"
                | "dynamic_tool"
                | "compaction"
                | "handoff"
                | "system_notice"
                | "error"
                | "subagent"
                | "workspace_preparation"
                | "screen_cell"
        ) {
            return Err(serde::de::Error::custom("invalid item body"));
        }
        Ok(Self {
            kind,
            fields: value.into_iter().collect(),
        })
    }
}

impl TurnItemBody {
    /// The wire `type` tag.
    pub fn type_tag(&self) -> &str {
        match self {
            Self::UserMessage { .. } => "user_message",
            Self::AssistantMessage { .. } => "assistant_message",
            Self::Reasoning { .. } => "reasoning",
            Self::ProposedPlan { .. } => "proposed_plan",
            Self::TodoList { .. } => "todo_list",
            Self::UserInputRequest { .. } => "user_input_request",
            Self::ApprovalRequest { .. } => "approval_request",
            Self::FileChange { .. } => "file_change",
            Self::CommandExecution { .. } => "command_execution",
            Self::WebSearch { .. } => "web_search",
            Self::FileSearch { .. } => "file_search",
            Self::Checkpoint { .. } => "checkpoint",
            Self::ThreadCreated { .. } => "thread_created",
            Self::DynamicTool { .. } => "dynamic_tool",
            Self::Compaction { .. } => "compaction",
            Self::Handoff { .. } => "handoff",
            Self::SystemNotice { .. } => "system_notice",
            Self::Error { .. } => "error",
            Self::Subagent { .. } => "subagent",
            Self::ScreenCell { .. } => "screen_cell",
            Self::WorkspacePreparation { .. } => "workspace_preparation",
            Self::Unknown(value) => &value.kind,
        }
    }
}

mod preparation_error {
    use serde::{Deserialize, Deserializer, Serializer};
    fn valid(value: &str) -> bool {
        value.encode_utf16().count() <= 2000
    }
    pub fn serialize<S: Serializer>(value: &str, s: S) -> Result<S::Ok, S::Error> {
        if !valid(value) {
            return Err(serde::ser::Error::custom("invalid preparation error"));
        }
        s.serialize_str(value)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
        let value = String::deserialize(d)?;
        if !valid(&value) {
            return Err(serde::de::Error::custom("invalid preparation error"));
        }
        Ok(value)
    }
}

fn preparation_log_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"anyOf":[{"type":"null"},{"type":"string","maxLength":6000,"description":"Rust also enforces at most 40 lines of 300 UTF-16 units each; JSON Schema counts Unicode code points."}]})
}

mod preparation_log {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    fn valid(value: &str) -> bool {
        value.encode_utf16().count() <= 6000
            && value.split('\n').count() <= 40
            && value
                .split('\n')
                .all(|line| line.encode_utf16().count() <= 300)
    }
    pub fn serialize<S: Serializer>(value: &Option<String>, s: S) -> Result<S::Ok, S::Error> {
        if value.as_deref().is_some_and(|v| !valid(v)) {
            return Err(serde::ser::Error::custom("invalid preparation log"));
        }
        value.serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
        let value = Option::<String>::deserialize(d)?;
        if value.as_deref().is_some_and(|v| !valid(v)) {
            return Err(serde::de::Error::custom("invalid preparation log"));
        }
        Ok(value)
    }
}
