//! UniFFI records and enums for canonical internal-delivery classification & Bot Chat D3 clean view.

use goat2_client_core::internal_delivery::{
    BoardWakeInfo, BotChatCleanViewDecision, BotChatCleanViewInput, BotChatItemKind,
    BotChatSuppressionReason, GateScriptOutputFrame, InternalDeliveryClassification,
    InternalDeliveryInput, InternalDeliveryKind, PrWatchDetail, PrWatchEvent, PrWatchItem,
    PrWatchStatus, PrWatchWake, RemoteReport, RemoteReportStatus, RemoteReportsMessage,
    StrippedInternalEnvelope,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiInternalDeliveryKind {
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

impl From<InternalDeliveryKind> for FfiInternalDeliveryKind {
    fn from(value: InternalDeliveryKind) -> Self {
        match value {
            InternalDeliveryKind::Automation => Self::Automation,
            InternalDeliveryKind::RemoteReports => Self::RemoteReports,
            InternalDeliveryKind::PrWatch => Self::PrWatch,
            InternalDeliveryKind::BoardWake => Self::BoardWake,
            InternalDeliveryKind::Watchdog => Self::Watchdog,
            InternalDeliveryKind::RuntimeNote => Self::RuntimeNote,
            InternalDeliveryKind::Decision => Self::Decision,
            InternalDeliveryKind::CrossThread => Self::CrossThread,
            InternalDeliveryKind::SystemNotice => Self::SystemNotice,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiInternalDeliveryInput {
    pub text: String,
    pub message_id: Option<String>,
    pub created_by: Option<String>,
    pub sender_thread_id: Option<String>,
    pub creation_source: Option<String>,
    pub scheduled_task_id: Option<String>,
    pub has_guest: bool,
    /// The bot whose own chat the sender thread is, looked up from the client's cards.
    #[uniffi(default = None)]
    pub sender_bot_id: Option<String>,
    #[uniffi(default = None)]
    pub sender_bot_name: Option<String>,
}

impl From<FfiInternalDeliveryInput> for InternalDeliveryInput {
    fn from(value: FfiInternalDeliveryInput) -> Self {
        Self {
            text: value.text,
            message_id: value.message_id,
            created_by: value.created_by,
            sender_thread_id: value.sender_thread_id,
            creation_source: value.creation_source,
            scheduled_task_id: value.scheduled_task_id,
            has_guest: value.has_guest,
            sender_bot_id: value.sender_bot_id,
            sender_bot_name: value.sender_bot_name,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiStrippedInternalEnvelope {
    pub summary: String,
    pub body: String,
    pub sender_label: Option<String>,
    pub sender_thread_id: Option<String>,
    pub sender_machine: Option<String>,
}

impl From<StrippedInternalEnvelope> for FfiStrippedInternalEnvelope {
    fn from(value: StrippedInternalEnvelope) -> Self {
        Self {
            summary: value.summary,
            body: value.body,
            sender_label: value.sender_label,
            sender_thread_id: value.sender_thread_id,
            sender_machine: value.sender_machine,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiGateScriptOutputFrame {
    pub nonce: String,
    pub output: String,
    pub prompt_without_gate_frame: String,
}

impl From<GateScriptOutputFrame> for FfiGateScriptOutputFrame {
    fn from(value: GateScriptOutputFrame) -> Self {
        Self {
            nonce: value.nonce,
            output: value.output,
            prompt_without_gate_frame: value.prompt_without_gate_frame,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiRemoteReportStatus {
    Completed,
    Progress,
    NeedsInput,
    Failed,
    Unknown,
}

impl From<RemoteReportStatus> for FfiRemoteReportStatus {
    fn from(value: RemoteReportStatus) -> Self {
        match value {
            RemoteReportStatus::Completed => Self::Completed,
            RemoteReportStatus::Progress => Self::Progress,
            RemoteReportStatus::NeedsInput => Self::NeedsInput,
            RemoteReportStatus::Failed => Self::Failed,
            RemoteReportStatus::Unknown => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRemoteReport {
    pub id: String,
    pub sequence: Option<u32>,
    pub thread_id: Option<String>,
    pub machine: Option<String>,
    pub status: FfiRemoteReportStatus,
    pub status_text: String,
    pub observed_by_goat: bool,
    pub body: String,
    pub preview: String,
}

impl From<RemoteReport> for FfiRemoteReport {
    fn from(value: RemoteReport) -> Self {
        Self {
            id: value.id,
            sequence: value.sequence,
            thread_id: value.thread_id,
            machine: value.machine,
            status: value.status.into(),
            status_text: value.status_text,
            observed_by_goat: value.observed_by_goat,
            body: value.body,
            preview: value.preview,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRemoteReportsMessage {
    pub reports: Vec<FfiRemoteReport>,
    pub outside: String,
}

impl From<RemoteReportsMessage> for FfiRemoteReportsMessage {
    fn from(value: RemoteReportsMessage) -> Self {
        Self {
            reports: value.reports.into_iter().map(Into::into).collect(),
            outside: value.outside,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPrWatchStatus {
    Merged,
    Closed,
    Stopped,
    ChecksFailed,
    Conflict,
    QueueRemoved,
    Rebase,
    Approval,
    Comment,
    ChecksPassed,
    NoChecks,
    Other,
}

impl From<PrWatchStatus> for FfiPrWatchStatus {
    fn from(value: PrWatchStatus) -> Self {
        match value {
            PrWatchStatus::Merged => Self::Merged,
            PrWatchStatus::Closed => Self::Closed,
            PrWatchStatus::Stopped => Self::Stopped,
            PrWatchStatus::ChecksFailed => Self::ChecksFailed,
            PrWatchStatus::Conflict => Self::Conflict,
            PrWatchStatus::QueueRemoved => Self::QueueRemoved,
            PrWatchStatus::Rebase => Self::Rebase,
            PrWatchStatus::Approval => Self::Approval,
            PrWatchStatus::Comment => Self::Comment,
            PrWatchStatus::ChecksPassed => Self::ChecksPassed,
            PrWatchStatus::NoChecks => Self::NoChecks,
            PrWatchStatus::Other => Self::Other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPrWatchDetail {
    pub text: String,
    pub url: Option<String>,
}

impl From<PrWatchDetail> for FfiPrWatchDetail {
    fn from(value: PrWatchDetail) -> Self {
        Self {
            text: value.text,
            url: value.url,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPrWatchEvent {
    pub kind: FfiPrWatchStatus,
    pub count: Option<u32>,
    pub required: bool,
    pub commit: Option<String>,
    pub base: Option<String>,
    pub text: Option<String>,
    pub details: Vec<FfiPrWatchDetail>,
    pub earlier: bool,
}

impl From<PrWatchEvent> for FfiPrWatchEvent {
    fn from(value: PrWatchEvent) -> Self {
        Self {
            kind: value.kind.into(),
            count: value.count,
            required: value.required,
            commit: value.commit,
            base: value.base,
            text: value.text,
            details: value.details.into_iter().map(Into::into).collect(),
            earlier: value.earlier,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPrWatchItem {
    pub number: u64,
    pub url: String,
    pub status: FfiPrWatchStatus,
    pub events: Vec<FfiPrWatchEvent>,
    pub stopped_watching: bool,
}

impl From<PrWatchItem> for FfiPrWatchItem {
    fn from(value: PrWatchItem) -> Self {
        Self {
            number: value.number,
            url: value.url,
            status: value.status.into(),
            events: value.events.into_iter().map(Into::into).collect(),
            stopped_watching: value.stopped_watching,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPrWatchWake {
    pub items: Vec<FfiPrWatchItem>,
}

impl From<PrWatchWake> for FfiPrWatchWake {
    fn from(value: PrWatchWake) -> Self {
        Self {
            items: value.items.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiBoardWakeInfo {
    pub board_id: Option<String>,
    pub summary: String,
    pub body: String,
}

impl From<BoardWakeInfo> for FfiBoardWakeInfo {
    fn from(value: BoardWakeInfo) -> Self {
        Self {
            board_id: value.board_id,
            summary: value.summary,
            body: value.body,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiInternalDeliveryClassification {
    pub kind: FfiInternalDeliveryKind,
    pub watchdog_code: Option<String>,
    pub scheduled_task_id: Option<String>,
    pub sender_label: Option<String>,
    pub sender_thread_id: Option<String>,
    pub sender_machine: Option<String>,
    pub summary: String,
    pub body: String,
    pub gate_script_output: Option<FfiGateScriptOutputFrame>,
    pub remote_reports: Option<FfiRemoteReportsMessage>,
    pub pr_watch: Option<FfiPrWatchWake>,
    pub board_wake: Option<FfiBoardWakeInfo>,
    /// The bot that sent it, as the caller named it in the input.
    #[uniffi(default = None)]
    pub sender_bot_id: Option<String>,
    #[uniffi(default = None)]
    pub sender_bot_name: Option<String>,
    #[uniffi(default = false)]
    pub sender_is_bot: bool,
}

impl From<InternalDeliveryClassification> for FfiInternalDeliveryClassification {
    fn from(value: InternalDeliveryClassification) -> Self {
        Self {
            kind: value.kind.into(),
            watchdog_code: value.watchdog_code,
            scheduled_task_id: value.scheduled_task_id,
            sender_label: value.sender_label,
            sender_thread_id: value.sender_thread_id,
            sender_machine: value.sender_machine,
            summary: value.summary,
            body: value.body,
            gate_script_output: value.gate_script_output.map(Into::into),
            remote_reports: value.remote_reports.map(Into::into),
            pr_watch: value.pr_watch.map(Into::into),
            board_wake: value.board_wake.map(Into::into),
            sender_bot_id: value.sender_bot_id,
            sender_bot_name: value.sender_bot_name,
            sender_is_bot: value.sender_is_bot,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiBotChatItemKind {
    UserMessage,
    AssistantMessage,
    TurnMemory,
    ToolCall,
    SystemRow,
}

impl From<FfiBotChatItemKind> for BotChatItemKind {
    fn from(value: FfiBotChatItemKind) -> Self {
        match value {
            FfiBotChatItemKind::UserMessage => Self::UserMessage,
            FfiBotChatItemKind::AssistantMessage => Self::AssistantMessage,
            FfiBotChatItemKind::TurnMemory => Self::TurnMemory,
            FfiBotChatItemKind::ToolCall => Self::ToolCall,
            FfiBotChatItemKind::SystemRow => Self::SystemRow,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiBotChatSuppressionReason {
    InternalDelivery,
    SilentOrNoReply,
    EmptyAfterProtocolSanitize,
    BotChatRecalledMemoryHidden,
    BotChatWorkTraceHidden,
}

impl From<BotChatSuppressionReason> for FfiBotChatSuppressionReason {
    fn from(value: BotChatSuppressionReason) -> Self {
        match value {
            BotChatSuppressionReason::InternalDelivery => Self::InternalDelivery,
            BotChatSuppressionReason::SilentOrNoReply => Self::SilentOrNoReply,
            BotChatSuppressionReason::EmptyAfterProtocolSanitize => {
                Self::EmptyAfterProtocolSanitize
            }
            BotChatSuppressionReason::BotChatRecalledMemoryHidden => {
                Self::BotChatRecalledMemoryHidden
            }
            BotChatSuppressionReason::BotChatWorkTraceHidden => Self::BotChatWorkTraceHidden,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiBotChatCleanViewInput {
    pub is_bot_chat: bool,
    pub item_kind: FfiBotChatItemKind,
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
    /// The bot whose own chat the sender thread is, looked up from the client's cards.
    #[uniffi(default = None)]
    pub sender_bot_id: Option<String>,
    #[uniffi(default = None)]
    pub sender_bot_name: Option<String>,
}

impl From<FfiBotChatCleanViewInput> for BotChatCleanViewInput {
    fn from(value: FfiBotChatCleanViewInput) -> Self {
        Self {
            is_bot_chat: value.is_bot_chat,
            item_kind: value.item_kind.into(),
            text: value.text,
            streaming: value.streaming,
            has_attachments: value.has_attachments,
            tool_name: value.tool_name,
            message_id: value.message_id,
            created_by: value.created_by,
            sender_thread_id: value.sender_thread_id,
            creation_source: value.creation_source,
            scheduled_task_id: value.scheduled_task_id,
            has_guest: value.has_guest,
            sender_bot_id: value.sender_bot_id,
            sender_bot_name: value.sender_bot_name,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiBotChatCleanViewDecision {
    pub hidden: bool,
    pub reason: Option<FfiBotChatSuppressionReason>,
    pub sanitized_text: Option<String>,
    pub classification: Option<FfiInternalDeliveryClassification>,
}

impl From<BotChatCleanViewDecision> for FfiBotChatCleanViewDecision {
    fn from(value: BotChatCleanViewDecision) -> Self {
        Self {
            hidden: value.hidden,
            reason: value.reason.map(Into::into),
            sanitized_text: value.sanitized_text,
            classification: value.classification.map(Into::into),
        }
    }
}
