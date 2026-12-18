//! Notes CRUD, conflict resolution, and note-to-work handoff controller (`M1-G2`).
//!
//! Disjoint lane ownership: `M1-G2` owns `crates/goat2-client-core/src/domains/notes/**` and
//! `crates/goat2-client-ffi/src/domains_parity_ffi.rs`.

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

/// Typed error surface for `M1-G2` notes domain operations.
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
    #[error(transparent)]
    Domain(#[from] DomainError),
}
