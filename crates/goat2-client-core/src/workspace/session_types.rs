//! Pure domain types for the `M1-D` thread detail session reducer and focus/freeze state.

use crate::changes::CHANGE_OVERHEAD_BYTES;
use crate::workspace::types::WorkspaceTab;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Composite identifier for one thread session across paired environments.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSessionKey {
    pub environment_id: String,
    pub thread_id: String,
}

impl ThreadSessionKey {
    pub fn new(environment_id: impl Into<String>, thread_id: impl Into<String>) -> Self {
        Self {
            environment_id: environment_id.into(),
            thread_id: thread_id.into(),
        }
    }

    pub fn validate(&self) -> Result<(), (&'static str, &'static str)> {
        if self.environment_id.trim().is_empty() {
            return Err(("environment_id", "must not be empty"));
        }
        if self.thread_id.trim().is_empty() {
            return Err(("thread_id", "must not be empty"));
        }
        Ok(())
    }
}

/// Turn lifecycle state for a thread detail session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnLifecycleStatus {
    #[default]
    Idle,
    Running,
    Waiting,
    NeedsInput,
    Completed,
    Failed,
}

/// Semantic kind of one conversation timeline item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversationItemKind {
    UserMessage,
    AssistantMessage,
    Reasoning,
    ToolCall,
    ToolResult,
    ApprovalCard,
    AskCard,
    SystemNotice,
}

/// One ordered item in a thread detail session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationItem {
    pub item_id: String,
    pub turn_id: Option<String>,
    pub kind: ConversationItemKind,
    pub text: String,
    pub text_utf16_len: u64,
    pub streaming: bool,
    pub tool_name: Option<String>,
    pub tool_status: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl ConversationItem {
    pub(crate) fn estimated_bytes(&self) -> u64 {
        (self.item_id.len()
            + self.turn_id.as_ref().map_or(0, String::len)
            + self.text.len()
            + self.tool_name.as_ref().map_or(0, String::len)
            + self.tool_status.as_ref().map_or(0, String::len)) as u64
            + CHANGE_OVERHEAD_BYTES
    }
}

/// Streaming text delta anchored to an authoritative snapshot `base: u64` revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamingDelta {
    pub item_id: String,
    pub base: u64,
    pub seq: u64,
    pub offset_utf16: u64,
    pub text: String,
    pub is_final: bool,
    pub updated_at_ms: i64,
}

/// Detailed disposition when applying a [`StreamingDelta`] to a thread session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StreamApplyStatus {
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

/// Result returned when applying one streaming delta.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamApplyOutcome {
    pub status: StreamApplyStatus,
    pub revision: u64,
    pub current_text_utf16_len: u64,
    pub needs_resync: bool,
}

/// Whether a pending approval can be answered live or is no longer resumable.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalResponseCapability {
    #[default]
    Live,
    NotResumable,
}

/// Pending tool/action approval card attached to a thread session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingApprovalCard {
    pub request_id: String,
    pub item_id: Option<String>,
    pub request_kind: String,
    pub title: String,
    pub detail: String,
    pub reason: Option<String>,
    pub app_name: Option<String>,
    pub options: Vec<String>,
    pub response_capability: ApprovalResponseCapability,
    pub supports_feedback: bool,
    pub created_at_ms: i64,
}

/// Per-element overhead charged for serialized vector entries (options, questions) so large
/// collections of empty strings cannot bypass byte-budgeted FFI draining.
const VEC_ELEM_OVERHEAD_BYTES: u64 = 16;

impl PendingApprovalCard {
    pub(crate) fn estimated_bytes(&self) -> u64 {
        let opts_bytes: u64 = self
            .options
            .iter()
            .map(|opt| (opt.len() as u64).saturating_add(VEC_ELEM_OVERHEAD_BYTES))
            .fold(0u64, u64::saturating_add);
        let scalar_bytes = (self.request_id.len()
            + self.item_id.as_ref().map_or(0, String::len)
            + self.request_kind.len()
            + self.title.len()
            + self.detail.len()
            + self.reason.as_ref().map_or(0, String::len)
            + self.app_name.as_ref().map_or(0, String::len)) as u64;
        scalar_bytes
            .saturating_add(opts_bytes)
            .saturating_add(CHANGE_OVERHEAD_BYTES)
    }
}

/// One selectable option in a `request.ask` question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskOption {
    pub option_id: String,
    pub label: String,
    pub description: Option<String>,
}

/// One structured question inside a pending `request.ask` card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskQuestion {
    pub question_id: String,
    pub prompt: String,
    pub options: Vec<AskOption>,
    pub multi_select: bool,
    pub allow_free_text: bool,
}

/// Pending `request.ask` (user input) card attached to a thread session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingAskCard {
    pub request_id: String,
    pub item_id: Option<String>,
    pub title: Option<String>,
    pub questions: Vec<AskQuestion>,
    pub dismissible: bool,
    pub created_at_ms: i64,
}

impl PendingAskCard {
    pub(crate) fn estimated_bytes(&self) -> u64 {
        let q_bytes: u64 = self
            .questions
            .iter()
            .map(|q| {
                let opt_bytes: u64 = q
                    .options
                    .iter()
                    .map(|o| {
                        ((o.option_id.len()
                            + o.label.len()
                            + o.description.as_ref().map_or(0, String::len))
                            as u64)
                            .saturating_add(VEC_ELEM_OVERHEAD_BYTES)
                    })
                    .fold(0u64, u64::saturating_add);
                ((q.question_id.len() + q.prompt.len()) as u64)
                    .saturating_add(VEC_ELEM_OVERHEAD_BYTES)
                    .saturating_add(opt_bytes)
            })
            .fold(0u64, u64::saturating_add);
        let scalar_bytes = (self.request_id.len()
            + self.item_id.as_ref().map_or(0, String::len)
            + self.title.as_ref().map_or(0, String::len)) as u64;
        scalar_bytes
            .saturating_add(q_bytes)
            .saturating_add(CHANGE_OVERHEAD_BYTES)
    }
}

/// Authoritative snapshot of one thread detail session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSessionSnapshot {
    pub key: ThreadSessionKey,
    pub base_revision: u64,
    pub turn_id: Option<String>,
    pub turn_status: TurnLifecycleStatus,
    pub error_message: Option<String>,
    pub items: Vec<ConversationItem>,
    pub pending_approvals: Vec<PendingApprovalCard>,
    pub pending_asks: Vec<PendingAskCard>,
}

/// Active-scope focus & hidden-tab freeze state driving UI delta suppression and coalescing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FocusState {
    pub active_tab: WorkspaceTab,
    pub active_thread: Option<ThreadSessionKey>,
    pub hidden_tabs: BTreeSet<WorkspaceTab>,
    pub is_foreground: bool,
}

impl Default for FocusState {
    fn default() -> Self {
        Self {
            active_tab: WorkspaceTab::Threads,
            active_thread: None,
            hidden_tabs: BTreeSet::new(),
            is_foreground: true,
        }
    }
}

impl FocusState {
    /// True when workspace thread-list changes should be delivered live rather than frozen.
    pub fn is_list_visible(&self) -> bool {
        self.is_foreground && !self.hidden_tabs.contains(&WorkspaceTab::Threads)
    }

    /// True when changes for `key` should be delivered live rather than frozen.
    pub fn is_session_visible(&self, key: &ThreadSessionKey) -> bool {
        self.is_foreground
            && !self.hidden_tabs.contains(&self.active_tab)
            && self.active_thread.as_ref() == Some(key)
    }
}

/// Diagnostic counters for the workspace core store.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceStats {
    pub revision: u64,
    pub project_count: u64,
    pub thread_count: u64,
    pub open_sessions: u64,
    pub pending_changes: u64,
    pub deferred_dirty_scopes: u64,
    pub suppressed_frozen_events: u64,
}
