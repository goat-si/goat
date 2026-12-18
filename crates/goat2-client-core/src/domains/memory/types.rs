//! Plain data records, errors, and change events for the `memory` domain store.

use crate::contracts::RpcRequestSpec;
use crate::domains::DomainError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Scope of a Memory v2 query or mutation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryScope {
    Workspace,
    Personal,
    All,
}

/// Memory storage bucket distinguishing shared memory from bot-scoped memory.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MemoryBucket {
    Shared,
    Bot { bot_id: String },
}

/// Classification of a memory entry shown in the browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryEntryKind {
    Fact,
    Rule,
    Preference,
    Episode,
}

/// Typed error surface for `M1-H2` memory domain operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MemoryDomainError {
    #[error("memory entry `{entry_id}` was not found")]
    NotFound { entry_id: String },
    #[error(
        "memory entry `{entry_id}` revision mismatch (expected `{expected_revision}`, actual `{actual_revision}`)"
    )]
    RevisionMismatch {
        entry_id: String,
        expected_revision: String,
        actual_revision: String,
    },
    #[error("memory mutation `{mutation_id}` was not found")]
    MutationNotFound { mutation_id: String },
    #[error("memory mutation queue reached capacity ({limit})")]
    MutationQueueFull { limit: u64 },
    #[error("memory entry `{entry_id}` is read-only")]
    ReadOnlyEntry { entry_id: String },
    #[error("memory content cannot be empty")]
    EmptyContent,
    #[error("memory content exceeds limit ({bytes} > {max})")]
    ContentTooLarge { bytes: u64, max: u64 },
    #[error("invalid memory bot id: cannot be empty")]
    InvalidBotId,
    #[error("memory environment `{actual}` does not match store environment `{expected}`")]
    EnvironmentMismatch { expected: String, actual: String },
    #[error("invalid memory entry id: {reason}")]
    InvalidEntryId { reason: String },
    #[error("invalid mutation state transition for `{mutation_id}`: {reason}")]
    InvalidMutationTransition { mutation_id: String, reason: String },
    #[error(transparent)]
    Domain(#[from] DomainError),
}

/// One fact, rule, preference, or episode entry in the memory browser.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryEntry {
    pub entry_id: String,
    pub environment_id: String,
    pub bucket: MemoryBucket,
    pub scope: MemoryScope,
    pub kind: MemoryEntryKind,
    pub title: String,
    pub content: String,
    pub tags: Vec<String>,
    pub revision: String,
    pub updated_at_ms: u64,
    pub read_only: bool,
}

/// Active browser filter & search query state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemorySearchState {
    pub bucket_filter: Option<MemoryBucket>,
    pub scope: MemoryScope,
    pub kind_filter: Option<MemoryEntryKind>,
    pub query: String,
    /// True when the host reported an incomplete search scan (empty results never prove absence).
    pub incomplete: bool,
    pub incomplete_reason: Option<String>,
}

impl Default for MemorySearchState {
    fn default() -> Self {
        Self {
            bucket_filter: None,
            scope: MemoryScope::All,
            kind_filter: None,
            query: String::new(),
            incomplete: false,
            incomplete_reason: None,
        }
    }
}

/// Mutation payload queued for host dispatch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MemoryMutationKind {
    Edit {
        title: String,
        content: String,
        tags: Vec<String>,
    },
    Delete {
        reason: Option<String>,
    },
}

/// Lifecycle state of a queued memory edit or delete mutation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum MemoryMutationStatus {
    Queued,
    InFlight,
    Committed,
    Conflict { actual_revision: String },
    Failed { reason: String },
    Cancelled,
}

/// Queued edit or delete mutation with immutable target identity and optimistic revision guard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingMemoryMutation {
    pub mutation_id: String,
    pub entry_id: String,
    pub target_bucket: MemoryBucket,
    pub target_scope: MemoryScope,
    pub expected_revision: String,
    pub kind: MemoryMutationKind,
    pub status: MemoryMutationStatus,
    pub request: RpcRequestSpec,
    pub queued_at_ms: u64,
}

/// Revisioned change emitted by [`crate::domains::memory::MemoryStore`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MemoryChange {
    EntriesHydrated {
        entry_count: u64,
        incomplete: bool,
    },
    EntryUpserted {
        entry_id: String,
        revision: String,
    },
    EntryRemoved {
        entry_id: String,
    },
    SearchStateUpdated {
        matched_count: u64,
        incomplete: bool,
    },
    MutationQueued {
        mutation_id: String,
        entry_id: String,
    },
    MutationUpdated {
        mutation_id: String,
        entry_id: String,
        status: MemoryMutationStatus,
    },
}

impl MemoryChange {
    /// Approximate budget cost in bytes for bounded 64 KiB draining.
    pub fn byte_cost(&self) -> u64 {
        const BASE_OVERHEAD: u64 = 64;
        let payload = match self {
            Self::EntriesHydrated { .. } | Self::SearchStateUpdated { .. } => 16,
            Self::EntryUpserted { entry_id, revision } => (entry_id.len() + revision.len()) as u64,
            Self::EntryRemoved { entry_id } => entry_id.len() as u64,
            Self::MutationQueued {
                mutation_id,
                entry_id,
            } => (mutation_id.len() + entry_id.len()) as u64,
            Self::MutationUpdated {
                mutation_id,
                entry_id,
                status,
            } => {
                let extra = match status {
                    MemoryMutationStatus::Conflict { actual_revision } => actual_revision.len(),
                    MemoryMutationStatus::Failed { reason } => reason.len(),
                    _ => 0,
                };
                (mutation_id.len() + entry_id.len() + extra) as u64
            }
        };
        BASE_OVERHEAD.saturating_add(payload)
    }
}

/// Bounded batch of drained `memory` changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryChangeBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub changes: Vec<MemoryChange>,
    pub has_more: bool,
}
