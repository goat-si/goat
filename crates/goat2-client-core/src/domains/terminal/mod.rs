//! Interactive PTY terminal session controller, wake recovery, and predictive echo state (`M1-G1`).
//!
//! Disjoint lane ownership: `M1-G1` owns `crates/goat2-client-core/src/domains/terminal/**` and
//! `crates/goat2-client-ffi/src/domains_mvp_ffi.rs`.

use crate::domains::DomainError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// PTY terminal grid dimensions in character cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalDimensions {
    pub cols: u16,
    pub rows: u16,
}

/// Typed error surface for `M1-G1` terminal session operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TerminalDomainError {
    #[error("terminal dimensions {cols}x{rows} are invalid")]
    InvalidDimensions { cols: u16, rows: u16 },
    #[error("terminal session `{session_id}` is closed")]
    SessionClosed { session_id: String },
    #[error(transparent)]
    Domain(#[from] DomainError),
}
