//! Plain data records, errors, and change events for the `notes` domain store.

use crate::contracts::RpcRequestSpec;
use crate::domains::DomainError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Resolution strategy when a note edit conflicts with a newer host revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteConflictResolution {
    KeepLocal,
    KeepRemote,
    SaveAsCopy,
}

/// Typed error surface for `M1-H2` notes domain operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NotesDomainError {
    #[error(
        "note `{note_id}` revision conflict (expected {expected_version}, got {actual_version})"
    )]
    RevisionConflict {
        note_id: String,
        expected_version: u64,
        actual_version: u64,
    },
    #[error("note `{note_id}` was not found")]
    NotFound { note_id: String },
    #[error("note `{note_id}` has no active conflict")]
    ConflictNotActive { note_id: String },
    #[error("note title cannot be empty")]
    EmptyTitle,
    #[error("note title exceeds limit ({actual} > {limit})")]
    TitleTooLong { actual: u64, limit: u64 },
    #[error("note body exceeds limit ({bytes} > {max})")]
    ContentTooLarge { bytes: u64, max: u64 },
    #[error("invalid note tag `{tag}`")]
    InvalidTag { tag: String },
    #[error("note environment `{actual}` does not match store environment `{expected}`")]
    EnvironmentMismatch { expected: String, actual: String },
    #[error("invalid note id: {reason}")]
    InvalidNoteId { reason: String },
    #[error(transparent)]
    Domain(#[from] DomainError),
}

/// Kind of entry tracked in the structured notes/artifacts catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteItemKind {
    Note,
    Artifact,
}

/// Authoritative committed note or artifact entry synced from the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteRecord {
    pub note_id: String,
    pub environment_id: String,
    pub kind: NoteItemKind,
    pub title: String,
    pub body: String,
    pub tags: Vec<String>,
    pub pinned: bool,
    pub version: u64,
    pub updated_at_ms: u64,
    pub content_hash: Option<String>,
}

/// Uncommitted local draft editing a note from a specific `base_version`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteDraft {
    pub note_id: String,
    pub base_version: u64,
    pub title: String,
    pub body: String,
    pub tags: Vec<String>,
    pub updated_at_ms: u64,
    pub dirty: bool,
}

/// Detected conflict between a dirty local draft and a newer remote revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteConflict {
    pub note_id: String,
    pub base_version: u64,
    pub remote_version: u64,
    pub local_title: String,
    pub local_body: String,
    pub local_tags: Vec<String>,
    pub remote_title: String,
    pub remote_body: String,
    pub remote_tags: Vec<String>,
}

/// Deterministic catalog search & tag filter criteria.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteFilter {
    pub query: String,
    pub required_tags: Vec<String>,
    pub kind: Option<NoteItemKind>,
    pub pinned_only: bool,
}

/// Outcome of resolving an active note conflict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteConflictOutcome {
    pub note_id: String,
    pub resolution: NoteConflictResolution,
    pub request: Option<RpcRequestSpec>,
    pub copy_title: Option<String>,
}

/// Revisioned change event emitted by [`crate::domains::notes::NotesStore`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NotesChange {
    CatalogHydrated {
        note_count: u64,
        conflict_count: u64,
    },
    NoteUpserted {
        note_id: String,
        version: u64,
    },
    NoteDeleted {
        note_id: String,
    },
    DraftUpdated {
        note_id: String,
        base_version: u64,
        dirty: bool,
    },
    ConflictDetected {
        note_id: String,
        base_version: u64,
        remote_version: u64,
    },
    ConflictResolved {
        note_id: String,
        resolution: NoteConflictResolution,
    },
    FilterUpdated {
        matched_count: u64,
    },
}

impl NotesChange {
    /// Approximate budget cost in bytes for bounded 64 KiB draining.
    pub fn byte_cost(&self) -> u64 {
        const BASE_OVERHEAD: u64 = 64;
        let payload = match self {
            Self::CatalogHydrated { .. } | Self::FilterUpdated { .. } => 16,
            Self::NoteUpserted { note_id, .. }
            | Self::NoteDeleted { note_id }
            | Self::DraftUpdated { note_id, .. }
            | Self::ConflictDetected { note_id, .. }
            | Self::ConflictResolved { note_id, .. } => note_id.len() as u64,
        };
        BASE_OVERHEAD.saturating_add(payload)
    }
}

/// Bounded batch of drained `notes` changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotesChangeBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub changes: Vec<NotesChange>,
    pub has_more: bool,
}
