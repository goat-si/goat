//! Structured redaction-safe client diagnostics and startup metrics (`M1-H1`).
//!
//! Disjoint lane ownership: `M1-H1` owns `crates/goat2-client-core/src/diagnostics/**` and
//! `crates/goat2-client-ffi/src/core_platform_ffi.rs`.

use crate::contracts::CoreContractError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Severity level for structured diagnostic records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSeverity {
    Debug,
    Info,
    Warn,
    Error,
}

/// Typed error surface for `M1-H1` diagnostics export operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DiagnosticsError {
    #[error("diagnostic bundle export failed: {reason}")]
    ExportFailed { reason: String },
    #[error(transparent)]
    Contract(#[from] CoreContractError),
}
