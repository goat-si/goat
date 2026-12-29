//! Feature domain controllers over host RPC (`M1-G1` MVP + `M1-G2` Parity).
//!
//! Parent module owned by `M1-0` so `M1-G1` (`diff_read`, `terminal`) and `M1-G2`
//! (`prs`, `files`, `git_write`, `notes`, `memory`, `media_studio`, `live_view`)
//! execute in strictly disjoint subdirectories without modifying this file.

pub mod agent_approvals;
pub mod artifacts;
pub mod bot_session;
pub mod cloud_agents;
pub mod connectors;
pub mod conversation_find;
pub mod diff_read;
pub mod external_jobs;
pub mod files;
pub mod git_write;
pub mod live_view;
pub mod live_voice;
pub mod media_studio;
pub mod memory;
pub mod notes;
pub mod project_sections;
pub mod prs;
pub mod settings_suite;
pub mod side_chats;
pub mod terminal;
pub mod thread_groups;
pub mod thread_reads;
pub mod usage_queue;
pub mod workflows;

use crate::contracts::CoreContractError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Enumeration of all registered M1-G feature domains.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DomainKind {
    DiffRead,
    Terminal,
    Prs,
    Files,
    GitWrite,
    Notes,
    Memory,
    MediaStudio,
    LiveView,
}

impl DomainKind {
    /// All nine registered feature domains in canonical order.
    pub const ALL: [DomainKind; 9] = [
        DomainKind::DiffRead,
        DomainKind::Terminal,
        DomainKind::Prs,
        DomainKind::Files,
        DomainKind::GitWrite,
        DomainKind::Notes,
        DomainKind::Memory,
        DomainKind::MediaStudio,
        DomainKind::LiveView,
    ];
}

/// Shared domain-layer error envelope wrapping per-domain RPC and validation failures.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DomainError {
    #[error("domain {domain:?} invalid input `{field}`: {reason}")]
    InvalidInput {
        domain: DomainKind,
        field: String,
        reason: String,
    },
    #[error("domain {domain:?} operation `{operation}` failed: {reason}")]
    OperationFailed {
        domain: DomainKind,
        operation: String,
        reason: String,
    },
    #[error(transparent)]
    Contract(#[from] CoreContractError),
}
