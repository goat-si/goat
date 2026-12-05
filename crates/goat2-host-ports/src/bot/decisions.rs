//! The argument types of `decision.list` / `decision.read` and the inbox read error, moved from goat2-host
//! `bot/decisions.rs` (PART_HOT Wave 2 W2-ports): `McpHost` and the inbox feed name them.

use goat2_contracts::DecisionStatus;
use serde::{Deserialize, Serialize};

/// `decision.list`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DecisionListArgs {
    /// Only `open` items are kept by GOAT 2; answered ones are in the asking thread's log.
    #[serde(default)]
    pub status: Option<DecisionStatus>,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub cursor: Option<String>,
    /// Only this machine's items: this host's name or node id, or a machine the caller launched
    /// a worker on (v1 `DecisionListInput.host`). Absent: this host and every such machine.
    #[serde(default)]
    pub host: Option<String>,
}

/// `decision.read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DecisionReadArgs {
    pub id: String,
    /// The asking thread's machine (v1 `DecisionGetInput.host`); absent: this host, else the
    /// caller's launch on another machine that owns the thread.
    #[serde(default)]
    pub host: Option<String>,
}

/// Why the decisions could not be read (fixed text, never a path or a value). A thread deleted
/// while it is read is no error (it has no items). A read that failed this time (I/O, the card
/// index) fails the whole read, so nobody is shown an item missing its question or its time and
/// the caller retries (v1 DecisionFeed.ts:120). A thread the store holds as damaged (a corrupt
/// or replaced log, a line from a newer build, a poisoned thread) stays so until a restart: it
/// is [InboxError::Damaged], which costs only that thread's items and is reported beside the
/// others ([InboxRead::unreadable]); v1 read one database snapshot and had no such case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InboxError {
    #[error("a thread's state could not be read")]
    Fold,
    #[error("a thread's log could not be read")]
    Log,
    #[error("a thread's log is damaged and cannot be read until the host restarts")]
    Damaged,
}
