//! Workspace shell, Bots roster, Inbox, Fleet, Projects, and Usage projectors (`M1-D`).
//!
//! Disjoint lane ownership: `M1-D` owns `crates/goat2-client-core/src/workspace/**` and
//! `crates/goat2-client-ffi/src/workspace_ffi.rs`.

use crate::contracts::CoreContractError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Top-level workspace tabs shared between iOS (`TabView`/`NavigationSplitView`) and Android (`NavigationBar`/`Rail`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceTab {
    Bots,
    Threads,
    Inbox,
    Library,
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
}

/// Typed error surface for `M1-D` workspace projection operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WorkspaceError {
    #[error("invalid workspace query `{field}`: {reason}")]
    InvalidQuery { field: String, reason: String },
    #[error("workspace item `{id}` was not found")]
    NotFound { id: String },
    #[error(transparent)]
    Contract(#[from] CoreContractError),
}
