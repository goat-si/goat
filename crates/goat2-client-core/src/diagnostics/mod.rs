//! Structured redaction-safe client diagnostics ring buffer and support bundle export (`M1-G`).
//!
//! Pure deterministic core reusable by Web/WASM, iOS, and Android.
//!
//! Security invariants:
//! - Every diagnostic message, component name, structured field, and support-bundle metadata value
//!   is scrubbed by [`redact_text`] before entering the ring buffer AND again on export.
//! - Strips Bearer tokens, DPoP proofs, JWTs, Authorization/Cookie/Set-Cookie headers, URL
//!   userinfo and query/fragment secrets, PEM private keys, JSON/key-value secrets, and known
//!   credential prefixes (`sk-`, `ghp_`, `g2h_`, `pen1:`, `AKIA...`).
//! - Strictly bounded entry count, per-entry message size, field count, and total memory budget.

mod collector;
mod redact_common;
mod redactor;
mod url_redact;

#[cfg(test)]
mod tests;

pub use collector::{
    DEFAULT_DIAGNOSTICS_CAPACITY, DiagnosticsCollector, MAX_DIAGNOSTICS_CAPACITY,
    MAX_DIAGNOSTICS_TOTAL_BYTES, MAX_FIELDS_PER_ENTRY, MAX_MESSAGE_BYTES, PreparedDiagnosticRecord,
};
pub use redact_common::{MAX_REDACT_INPUT_BYTES, REDACTED_PLACEHOLDER, is_sensitive_key};
pub use redactor::redact_text;
pub use url_redact::redact_url;

use std::collections::BTreeMap;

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

/// One redacted structured diagnostic entry stored in the bounded ring buffer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticEntry {
    pub sequence: u64,
    pub timestamp_ms: u64,
    pub severity: DiagnosticSeverity,
    pub component: String,
    pub message: String,
    pub fields: BTreeMap<String, String>,
}

/// One startup or lifecycle timing marker recorded for support bundles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupMetric {
    pub phase: String,
    pub elapsed_ms: u64,
    pub recorded_at_ms: u64,
}

/// Redacted, deterministic JSON support bundle exported for bug reports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupportBundle {
    pub schema_version: u32,
    pub redacted: bool,
    pub app_version: String,
    pub platform: String,
    pub exported_at_ms: u64,
    pub dropped_count: u64,
    pub startup_metrics: Vec<StartupMetric>,
    pub entries: Vec<DiagnosticEntry>,
}

/// Typed error surface for diagnostics export operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DiagnosticsError {
    #[error("diagnostic bundle export failed: {reason}")]
    ExportFailed { reason: String },
    #[error(transparent)]
    Contract(#[from] CoreContractError),
}
