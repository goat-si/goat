//! What a storage scan and a cleanup answer: items, reports, selections, tickets and outcomes.

use serde::{Deserialize, Serialize};

use crate::reclaim::Area;

/// Category of a scanned storage area under `<data_dir>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageItemKind {
    Threads,
    Blobs,
    Logs,
    RotatedLogs,
    Temp,
    CardsIndex,
    SearchIndex,
    McpKeys,
    Worktrees,
    /// One removed worktree waiting in the trash.
    Trash,
    /// What the storage cleanup would remove of an area ([crate::reclaim::Area]); part of another item.
    AgentTemp,
    AgentCaches,
    AgentLogs,
    AgentConversations,
    Other,
}

impl StorageItemKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Threads => "threads",
            Self::Blobs => "blobs",
            Self::Logs => "logs",
            Self::RotatedLogs => "rotated_logs",
            Self::Temp => "temp",
            Self::CardsIndex => "cards_index",
            Self::SearchIndex => "search_index",
            Self::McpKeys => "mcp_keys",
            Self::Worktrees => "worktrees",
            Self::Trash => "trash",
            Self::AgentTemp => "agent_temp",
            Self::AgentCaches => "agent_caches",
            Self::AgentLogs => "agent_logs",
            Self::AgentConversations => "agent_conversations",
            Self::Other => "other",
        }
    }

    pub(super) fn is_removable_kind(self) -> bool {
        matches!(self, Self::RotatedLogs | Self::Trash) || self.area().is_some()
    }

    pub(super) fn area(self) -> Option<Area> {
        Some(match self {
            Self::AgentTemp => Area::AgentTemp,
            Self::AgentCaches => Area::AgentCaches,
            Self::AgentLogs => Area::AgentLogs,
            Self::AgentConversations => Area::AgentConversations,
            _ => return None,
        })
    }
}

/// Cleanup eligibility state of a scanned storage item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageItemState {
    Removable,
    NeedsAttention,
    Protected,
    ReportOnly,
}

/// One scanned item under `<data_dir>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageUsageItem {
    pub id: String,
    pub kind: StorageItemKind,
    pub path: String,
    pub label: String,
    pub bytes: u64,
    pub file_count: u64,
    pub state: StorageItemState,
    pub selected: bool,
    pub reason: String,
    pub token: String,
    /// The scan stopped before it had read all of this: `bytes` and `file_count` are a lower bound.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
}

/// Summary of a storage usage scan of `<data_dir>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageUsageReport {
    pub scanned_at: String,
    pub duration_ms: u64,
    pub data_dir: String,
    pub total_bytes: u64,
    pub removable_bytes: u64,
    pub items: Vec<StorageUsageItem>,
    pub notes: Vec<String>,
    /// Some item is `partial`, so `total_bytes` is a lower bound.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

/// Caller-provided selection referencing a specific scanned item and its identity token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageCleanSelection {
    pub id: String,
    pub token: String,
}

/// Single-use consent ticket binding a specific environment and exact set of `(id, token)` items.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageConsentTicket {
    pub approval_id: String,
    pub binding_digest: String,
    pub environment_id: String,
    pub items: Vec<StorageCleanSelection>,
    pub total_bytes: u64,
    pub summary: String,
    pub created_at: String,
    pub expires_at: String,
    pub approved: bool,
    pub consumed: bool,
    #[serde(default)]
    pub revoked: bool,
}

/// Per-item execution outcome during storage compaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageCleanItemResult {
    pub id: String,
    pub kind: StorageItemKind,
    pub path: String,
    pub outcome: String,
    pub reason: String,
    pub bytes: u64,
    pub removed_files: u64,
}

/// Outcome of requesting or executing a storage compaction operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum StorageCompactionOutcome {
    Preview {
        items: Vec<StorageUsageItem>,
        bytes: u64,
    },
    NeedsConsent {
        ticket: StorageConsentTicket,
    },
    Executed {
        results: Vec<StorageCleanItemResult>,
        freed_bytes: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        log_path: Option<String>,
    },
    Refused {
        code: String,
        message: String,
    },
}

impl StorageCleanItemResult {
    /// The result for an item that stayed.
    pub(super) fn kept(item: &StorageUsageItem, outcome: &str, reason: String) -> Self {
        Self {
            id: item.id.clone(),
            kind: item.kind,
            path: item.path.clone(),
            outcome: outcome.to_owned(),
            reason,
            bytes: 0,
            removed_files: 0,
        }
    }
}

impl StorageCompactionOutcome {
    pub(super) fn refused(code: &str, message: impl Into<String>) -> Self {
        Self::Refused {
            code: code.to_owned(),
            message: message.into(),
        }
    }
}
