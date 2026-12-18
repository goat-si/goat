//! Pure domain types for the `M1-D` workspace & thread-list projection.

use crate::changes::CHANGE_OVERHEAD_BYTES;
use crate::contracts::CoreContractError;
use crate::workspace::session_types::{
    ConversationItem, PendingApprovalCard, PendingAskCard, ThreadSessionKey, TurnLifecycleStatus,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Top-level workspace tabs shared between iOS (`TabView`/`NavigationSplitView`) and Android
/// (`NavigationBar`/`Rail`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceTab {
    Bots,
    Threads,
    Inbox,
    Library,
}

/// Ownership filter for the thread list (`OwnedAgentsOnly` matches "Only my agents").
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnershipFilter {
    #[default]
    All,
    OwnedAgentsOnly,
}

/// Row-level status derived for a workspace thread summary (matches web/mobile list priority).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ThreadStatus {
    Approval,
    Input,
    Request,
    Working,
    Waiting,
    Failed,
    Limited,
    #[default]
    Ready,
}

/// Logical list section for a thread row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadSection {
    Priority,
    Pinned,
    Active,
    Settled,
    Snoozed,
    Archived,
}

/// Deterministic sort order for projected thread lists.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadSortMode {
    #[default]
    PriorityThenRecent,
    UpdatedDesc,
    CreatedDesc,
}

/// How physical project checkouts group into logical workspace folders.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectGroupingMode {
    #[default]
    Repository,
    Folder,
    Separate,
}

/// Stable composite key identifying one physical project record.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectKey {
    pub environment_id: String,
    pub project_id: String,
}

impl ProjectKey {
    pub fn new(environment_id: impl Into<String>, project_id: impl Into<String>) -> Self {
        Self {
            environment_id: environment_id.into(),
            project_id: project_id.into(),
        }
    }
}

/// One workspace project/folder checkout projected from host state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRecord {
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

impl ProjectRecord {
    pub fn key(&self) -> ProjectKey {
        ProjectKey::new(self.environment_id.clone(), self.project_id.clone())
    }

    pub fn is_pinned(&self) -> bool {
        self.pinned_at_ms.is_some()
    }

    pub fn is_archived(&self) -> bool {
        self.archived_at_ms.is_some()
    }

    pub(crate) fn estimated_bytes(&self) -> u64 {
        (self.environment_id.len()
            + self.project_id.len()
            + self.title.len()
            + self.workspace_root.len()
            + self.repository_key.as_ref().map_or(0, String::len)
            + self.repository_display_name.as_ref().map_or(0, String::len)
            + self.repository_root_path.as_ref().map_or(0, String::len)) as u64
            + CHANGE_OVERHEAD_BYTES
    }
}

/// Logical grouped project/folder entry presented in workspace navigation & pickers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectGroupView {
    pub group_key: String,
    pub label: String,
    pub representative_environment_id: String,
    pub representative_project_id: String,
    pub member_keys: Vec<ProjectKey>,
    pub pinned: bool,
    pub archived: bool,
    pub thread_count: u32,
    pub active_thread_count: u32,
    pub latest_updated_at_ms: i64,
}

/// Summary row for a single thread in the workspace list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSummary {
    pub environment_id: String,
    pub thread_id: String,
    pub project_id: String,
    pub machine_id: Option<String>,
    pub folder_key: Option<String>,
    pub title: String,
    pub status: ThreadStatus,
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

impl ThreadSummary {
    pub fn key(&self) -> ThreadSessionKey {
        ThreadSessionKey::new(self.environment_id.clone(), self.thread_id.clone())
    }

    pub fn is_snoozed(&self, now_ms: Option<i64>) -> bool {
        match (self.snoozed_until_ms, now_ms) {
            (Some(until), Some(now)) => until > now,
            (Some(_), None) => true,
            (None, _) => false,
        }
    }

    pub(crate) fn estimated_bytes(&self) -> u64 {
        (self.environment_id.len()
            + self.thread_id.len()
            + self.project_id.len()
            + self.machine_id.as_ref().map_or(0, String::len)
            + self.folder_key.as_ref().map_or(0, String::len)
            + self.title.len()
            + self.pin_order_key.as_ref().map_or(0, String::len)
            + self.owner_agent_id.as_ref().map_or(0, String::len)
            + self.owner_account_id.as_ref().map_or(0, String::len)
            + self.parent_thread_id.as_ref().map_or(0, String::len)) as u64
            + CHANGE_OVERHEAD_BYTES
    }
}

/// Filter parameters for querying projected workspace thread cards.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadListFilter {
    pub environment_id: Option<String>,
    pub project_id: Option<String>,
    pub search_query: Option<String>,
    pub include_archived: bool,
    pub include_snoozed: bool,
    pub limit: Option<u32>,
    pub machine_id: Option<String>,
    pub folder_key: Option<String>,
    pub ownership: OwnershipFilter,
    pub owner_account_id: Option<String>,
    pub statuses: Vec<ThreadStatus>,
    pub pinned_only: bool,
    pub sort_mode: ThreadSortMode,
    pub now_ms: Option<i64>,
}

/// Projected workspace list snapshot at a specific monotonic revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadListSnapshot {
    pub revision: u64,
    pub total_matching: u64,
    pub threads: Vec<ThreadSummary>,
    pub project_groups: Vec<ProjectGroupView>,
}

/// Incremental delta event emitted for workspace list & thread session consumers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkspaceChange {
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
        project: ProjectRecord,
    },
    ProjectRemoved {
        revision: u64,
        key: ProjectKey,
    },
    ThreadUpserted {
        revision: u64,
        thread: ThreadSummary,
    },
    ThreadRemoved {
        revision: u64,
        key: ThreadSessionKey,
    },
    SessionReset {
        revision: u64,
        key: ThreadSessionKey,
        base_revision: u64,
    },
    SessionInvalidated {
        revision: u64,
        key: ThreadSessionKey,
        base_revision: u64,
    },
    SessionRemoved {
        revision: u64,
        key: ThreadSessionKey,
    },
    SessionItemUpserted {
        revision: u64,
        key: ThreadSessionKey,
        item: ConversationItem,
    },
    SessionItemRemoved {
        revision: u64,
        key: ThreadSessionKey,
        item_id: String,
    },
    SessionTextDelta {
        revision: u64,
        key: ThreadSessionKey,
        item_id: String,
        base: u64,
        offset_utf16: u64,
        text: String,
        is_final: bool,
    },
    SessionTurnUpdated {
        revision: u64,
        key: ThreadSessionKey,
        turn_id: Option<String>,
        status: TurnLifecycleStatus,
        error_message: Option<String>,
    },
    SessionApprovalUpserted {
        revision: u64,
        key: ThreadSessionKey,
        approval: PendingApprovalCard,
    },
    SessionApprovalResolved {
        revision: u64,
        key: ThreadSessionKey,
        request_id: String,
    },
    SessionAskUpserted {
        revision: u64,
        key: ThreadSessionKey,
        ask: PendingAskCard,
    },
    SessionAskResolved {
        revision: u64,
        key: ThreadSessionKey,
        request_id: String,
    },
}

impl WorkspaceChange {
    pub fn revision(&self) -> u64 {
        match self {
            Self::FullResyncRequired { revision }
            | Self::WorkspaceReset { revision, .. }
            | Self::ListInvalidated { revision }
            | Self::ProjectUpserted { revision, .. }
            | Self::ProjectRemoved { revision, .. }
            | Self::ThreadUpserted { revision, .. }
            | Self::ThreadRemoved { revision, .. }
            | Self::SessionReset { revision, .. }
            | Self::SessionInvalidated { revision, .. }
            | Self::SessionRemoved { revision, .. }
            | Self::SessionItemUpserted { revision, .. }
            | Self::SessionItemRemoved { revision, .. }
            | Self::SessionTextDelta { revision, .. }
            | Self::SessionTurnUpdated { revision, .. }
            | Self::SessionApprovalUpserted { revision, .. }
            | Self::SessionApprovalResolved { revision, .. }
            | Self::SessionAskUpserted { revision, .. }
            | Self::SessionAskResolved { revision, .. } => *revision,
        }
    }

    pub fn estimated_bytes(&self) -> u64 {
        match self {
            Self::FullResyncRequired { .. }
            | Self::WorkspaceReset { .. }
            | Self::ListInvalidated { .. } => CHANGE_OVERHEAD_BYTES,
            Self::ProjectUpserted { project, .. } => project.estimated_bytes(),
            Self::ProjectRemoved { key, .. } => {
                (key.environment_id.len() + key.project_id.len()) as u64 + CHANGE_OVERHEAD_BYTES
            }
            Self::ThreadUpserted { thread, .. } => thread.estimated_bytes(),
            Self::ThreadRemoved { key, .. }
            | Self::SessionReset { key, .. }
            | Self::SessionInvalidated { key, .. }
            | Self::SessionRemoved { key, .. } => {
                (key.environment_id.len() + key.thread_id.len()) as u64 + CHANGE_OVERHEAD_BYTES
            }
            Self::SessionItemUpserted { key, item, .. } => {
                (key.environment_id.len() + key.thread_id.len()) as u64 + item.estimated_bytes()
            }
            Self::SessionItemRemoved { key, item_id, .. } => {
                (key.environment_id.len() + key.thread_id.len() + item_id.len()) as u64
                    + CHANGE_OVERHEAD_BYTES
            }
            Self::SessionTextDelta {
                key, item_id, text, ..
            } => {
                (key.environment_id.len() + key.thread_id.len() + item_id.len() + text.len()) as u64
                    + CHANGE_OVERHEAD_BYTES
            }
            Self::SessionTurnUpdated {
                key,
                turn_id,
                error_message,
                ..
            } => {
                (key.environment_id.len()
                    + key.thread_id.len()
                    + turn_id.as_ref().map_or(0, String::len)
                    + error_message.as_ref().map_or(0, String::len)) as u64
                    + CHANGE_OVERHEAD_BYTES
            }
            Self::SessionApprovalUpserted { key, approval, .. } => {
                (key.environment_id.len() + key.thread_id.len()) as u64 + approval.estimated_bytes()
            }
            Self::SessionApprovalResolved {
                key, request_id, ..
            }
            | Self::SessionAskResolved {
                key, request_id, ..
            } => {
                (key.environment_id.len() + key.thread_id.len() + request_id.len()) as u64
                    + CHANGE_OVERHEAD_BYTES
            }
            Self::SessionAskUpserted { key, ask, .. } => {
                (key.environment_id.len() + key.thread_id.len()) as u64 + ask.estimated_bytes()
            }
        }
    }
}

/// One byte-bounded batch of drained workspace & session changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceChangeBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub changes: Vec<WorkspaceChange>,
    pub has_more: bool,
    pub estimated_bytes: u64,
}

/// Typed error surface for `M1-D` workspace projection operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WorkspaceError {
    #[error("invalid workspace query `{field}`: {reason}")]
    InvalidQuery { field: String, reason: String },
    #[error("workspace item `{id}` was not found")]
    NotFound { id: String },
    #[error("stale base revision for `{scope}`: expected {expected_base}, got {got_base}")]
    StaleBase {
        scope: String,
        expected_base: u64,
        got_base: u64,
    },
    #[error(transparent)]
    Contract(#[from] CoreContractError),
}
