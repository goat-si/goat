//! Owned, flat, UniFFI-ready types for canonical internal-delivery classification & Bot Chat D3 clean view.

use serde::{Deserialize, Serialize};

use super::remote_reports::RemoteReportsMessage;
use super::wakes::{BoardWakeInfo, GateScriptOutputFrame, PrWatchWake};

/// Canonical internal-delivery kind covering every non-person turn envelope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InternalDeliveryKind {
    Automation,
    RemoteReports,
    PrWatch,
    BoardWake,
    Watchdog,
    RuntimeNote,
    Decision,
    CrossThread,
    SystemNotice,
}

/// Input metadata for [`super::classify_internal_delivery`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InternalDeliveryInput {
    pub text: String,
    pub message_id: Option<String>,
    pub created_by: Option<String>,
    pub sender_thread_id: Option<String>,
    pub creation_source: Option<String>,
    pub scheduled_task_id: Option<String>,
    pub has_guest: bool,
    /// The bot whose own chat `sender_thread_id` is, looked up by the client from its cards. The
    /// message text never supplies it: an agent can write any name there.
    #[serde(default)]
    pub sender_bot_id: Option<String>,
    /// That bot's name.
    #[serde(default)]
    pub sender_bot_name: Option<String>,
}

/// Stripped envelope text and extracted sender metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StrippedInternalEnvelope {
    pub summary: String,
    pub body: String,
    pub sender_label: Option<String>,
    pub sender_thread_id: Option<String>,
    pub sender_machine: Option<String>,
}

/// Full structured classification of an internal / automation / system / cross-thread turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InternalDeliveryClassification {
    pub kind: InternalDeliveryKind,
    pub watchdog_code: Option<String>,
    pub scheduled_task_id: Option<String>,
    pub sender_label: Option<String>,
    pub sender_thread_id: Option<String>,
    pub sender_machine: Option<String>,
    pub summary: String,
    pub body: String,
    pub gate_script_output: Option<GateScriptOutputFrame>,
    pub remote_reports: Option<RemoteReportsMessage>,
    pub pr_watch: Option<PrWatchWake>,
    pub board_wake: Option<BoardWakeInfo>,
    /// The bot that sent it, from [InternalDeliveryInput::sender_bot_id].
    #[serde(default)]
    pub sender_bot_id: Option<String>,
    #[serde(default)]
    pub sender_bot_name: Option<String>,
    #[serde(default)]
    pub sender_is_bot: bool,
}

/// Turn item kind evaluated by Bot Chat D3 clean-view suppression.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotChatItemKind {
    #[default]
    UserMessage,
    AssistantMessage,
    TurnMemory,
    ToolCall,
    SystemRow,
}

/// Reason a turn item was hidden by Bot Chat D3 clean-view filtering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotChatSuppressionReason {
    InternalDelivery,
    SilentOrNoReply,
    EmptyAfterProtocolSanitize,
    BotChatRecalledMemoryHidden,
    BotChatWorkTraceHidden,
}

/// Input to [`super::evaluate_bot_chat_clean_view`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotChatCleanViewInput {
    pub is_bot_chat: bool,
    pub item_kind: BotChatItemKind,
    pub text: String,
    pub streaming: bool,
    pub has_attachments: bool,
    pub tool_name: Option<String>,
    pub message_id: Option<String>,
    pub created_by: Option<String>,
    pub sender_thread_id: Option<String>,
    pub creation_source: Option<String>,
    pub scheduled_task_id: Option<String>,
    pub has_guest: bool,
    /// The bot whose own chat `sender_thread_id` is, looked up by the client from its cards. The
    /// message text never supplies it: an agent can write any name there.
    #[serde(default)]
    pub sender_bot_id: Option<String>,
    /// That bot's name.
    #[serde(default)]
    pub sender_bot_name: Option<String>,
}

/// Deterministic D3 clean-view render decision for one feed item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotChatCleanViewDecision {
    pub hidden: bool,
    pub reason: Option<BotChatSuppressionReason>,
    pub sanitized_text: Option<String>,
    pub classification: Option<InternalDeliveryClassification>,
}
