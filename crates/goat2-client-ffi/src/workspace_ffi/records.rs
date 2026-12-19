//! Flat Swift 6 / Kotlin JNA friendly UniFFI records and enums for `M1-D`.

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiWorkspaceTab {
    Bots,
    Threads,
    Inbox,
    Library,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiOwnershipFilter {
    All,
    OwnedAgentsOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiThreadStatus {
    Approval,
    Input,
    Request,
    Working,
    Waiting,
    Failed,
    Limited,
    Ready,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiThreadSortMode {
    PriorityThenRecent,
    UpdatedDesc,
    CreatedDesc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiProjectGroupingMode {
    Repository,
    Folder,
    Separate,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiProjectKey {
    pub environment_id: String,
    pub project_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiProjectRecord {
    pub environment_id: String,
    pub project_id: String,
    pub title: String,
    pub workspace_root: String,
    pub repository_key: Option<String>,
    pub repository_display_name: Option<String>,
    pub repository_root_path: Option<String>,
    pub has_custom_title: bool,
    pub is_scratch: bool,
    pub pinned_at_ms: Option<i64>,
    pub archived_at_ms: Option<i64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiProjectGroupView {
    pub group_key: String,
    pub label: String,
    pub representative_environment_id: String,
    pub representative_project_id: String,
    pub member_keys: Vec<FfiProjectKey>,
    pub pinned: bool,
    pub archived: bool,
    pub thread_count: u32,
    pub active_thread_count: u32,
    pub latest_updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadSummary {
    pub environment_id: String,
    pub thread_id: String,
    pub project_id: String,
    pub machine_id: Option<String>,
    pub folder_key: Option<String>,
    pub title: String,
    pub status: FfiThreadStatus,
    pub pinned: bool,
    pub pinned_at_ms: Option<i64>,
    pub pin_order_key: Option<String>,
    pub archived: bool,
    pub archived_at_ms: Option<i64>,
    pub snoozed_until_ms: Option<i64>,
    pub settled: bool,
    pub unread: bool,
    pub has_pending_approvals: bool,
    pub has_pending_user_input: bool,
    pub pending_approval_count: u32,
    pub pending_ask_count: u32,
    pub is_owned_agent: bool,
    pub owner_agent_id: Option<String>,
    pub owner_account_id: Option<String>,
    pub parent_thread_id: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub last_prompt_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadListFilter {
    pub environment_id: Option<String>,
    pub project_id: Option<String>,
    pub search_query: Option<String>,
    pub include_archived: bool,
    pub include_snoozed: bool,
    pub limit: Option<u32>,
    pub machine_id: Option<String>,
    pub folder_key: Option<String>,
    pub ownership: FfiOwnershipFilter,
    pub owner_account_id: Option<String>,
    pub statuses: Vec<FfiThreadStatus>,
    pub pinned_only: bool,
    pub sort_mode: FfiThreadSortMode,
    pub now_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadListSnapshot {
    pub revision: u64,
    pub total_matching: u64,
    pub threads: Vec<FfiThreadSummary>,
    pub project_groups: Vec<FfiProjectGroupView>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadSessionKey {
    pub environment_id: String,
    pub thread_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiTurnLifecycleStatus {
    Idle,
    Running,
    Waiting,
    NeedsInput,
    Completed,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiConversationItemKind {
    UserMessage,
    AssistantMessage,
    Reasoning,
    ToolCall,
    ToolResult,
    ApprovalCard,
    AskCard,
    SystemNotice,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiConversationItem {
    pub item_id: String,
    pub turn_id: Option<String>,
    pub kind: FfiConversationItemKind,
    pub text: String,
    pub text_utf16_len: u64,
    pub streaming: bool,
    pub tool_name: Option<String>,
    pub tool_status: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiStreamingDelta {
    pub item_id: String,
    pub base: u64,
    pub seq: u64,
    pub offset_utf16: u64,
    pub text: String,
    pub is_final: bool,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiStreamApplyStatus {
    Applied,
    Duplicate,
    SessionNotOpen,
    ItemNotFound,
    StaleBase {
        expected_base: u64,
        got_base: u64,
    },
    FutureBase {
        expected_base: u64,
        got_base: u64,
    },
    OutOfOrderSeq {
        last_seq: u64,
        got_seq: u64,
    },
    OffsetGap {
        expected_offset: u64,
        got_offset: u64,
    },
    OffsetMismatch {
        expected_offset: u64,
        got_offset: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiStreamApplyOutcome {
    pub status: FfiStreamApplyStatus,
    pub revision: u64,
    pub current_text_utf16_len: u64,
    pub needs_resync: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiApprovalResponseCapability {
    Live,
    NotResumable,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPendingApprovalCard {
    pub request_id: String,
    pub item_id: Option<String>,
    pub request_kind: String,
    pub title: String,
    pub detail: String,
    pub reason: Option<String>,
    pub app_name: Option<String>,
    pub options: Vec<String>,
    pub response_capability: FfiApprovalResponseCapability,
    pub supports_feedback: bool,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiAskOption {
    pub option_id: String,
    pub label: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiAskQuestion {
    pub question_id: String,
    pub prompt: String,
    pub options: Vec<FfiAskOption>,
    pub multi_select: bool,
    pub allow_free_text: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPendingAskCard {
    pub request_id: String,
    pub item_id: Option<String>,
    pub title: Option<String>,
    pub questions: Vec<FfiAskQuestion>,
    pub dismissible: bool,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadSessionSnapshot {
    pub key: FfiThreadSessionKey,
    pub base_revision: u64,
    pub turn_id: Option<String>,
    pub turn_status: FfiTurnLifecycleStatus,
    pub error_message: Option<String>,
    pub items: Vec<FfiConversationItem>,
    pub pending_approvals: Vec<FfiPendingApprovalCard>,
    pub pending_asks: Vec<FfiPendingAskCard>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFocusState {
    pub active_tab: FfiWorkspaceTab,
    pub active_thread: Option<FfiThreadSessionKey>,
    pub hidden_tabs: Vec<FfiWorkspaceTab>,
    pub is_foreground: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiWorkspaceChange {
    FullResyncRequired {
        revision: u64,
    },
    WorkspaceReset {
        revision: u64,
        project_count: u64,
        thread_count: u64,
    },
    ListInvalidated {
        revision: u64,
    },
    ProjectUpserted {
        revision: u64,
        project: FfiProjectRecord,
    },
    ProjectRemoved {
        revision: u64,
        key: FfiProjectKey,
    },
    ThreadUpserted {
        revision: u64,
        thread: FfiThreadSummary,
    },
    ThreadRemoved {
        revision: u64,
        key: FfiThreadSessionKey,
    },
    SessionReset {
        revision: u64,
        key: FfiThreadSessionKey,
        base_revision: u64,
    },
    SessionInvalidated {
        revision: u64,
        key: FfiThreadSessionKey,
        base_revision: u64,
    },
    SessionRemoved {
        revision: u64,
        key: FfiThreadSessionKey,
    },
    SessionItemUpserted {
        revision: u64,
        key: FfiThreadSessionKey,
        item: FfiConversationItem,
    },
    SessionItemRemoved {
        revision: u64,
        key: FfiThreadSessionKey,
        item_id: String,
    },
    SessionTextDelta {
        revision: u64,
        key: FfiThreadSessionKey,
        item_id: String,
        base: u64,
        offset_utf16: u64,
        text: String,
        is_final: bool,
    },
    SessionTurnUpdated {
        revision: u64,
        key: FfiThreadSessionKey,
        turn_id: Option<String>,
        status: FfiTurnLifecycleStatus,
        error_message: Option<String>,
    },
    SessionApprovalUpserted {
        revision: u64,
        key: FfiThreadSessionKey,
        approval: FfiPendingApprovalCard,
    },
    SessionApprovalResolved {
        revision: u64,
        key: FfiThreadSessionKey,
        request_id: String,
    },
    SessionAskUpserted {
        revision: u64,
        key: FfiThreadSessionKey,
        ask: FfiPendingAskCard,
    },
    SessionAskResolved {
        revision: u64,
        key: FfiThreadSessionKey,
        request_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWorkspaceChangeBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub changes: Vec<FfiWorkspaceChange>,
    pub has_more: bool,
    pub estimated_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiWorkspaceHandleStats {
    pub revision: u64,
    pub project_count: u64,
    pub thread_count: u64,
    pub open_sessions: u64,
    pub pending_changes: u64,
    pub deferred_dirty_scopes: u64,
    pub suppressed_frozen_events: u64,
    pub listener_attached: bool,
    pub listener_failures: u64,
}
