//! Media Studio generation jobs, provider options, and gallery asset controller (`M1-G2`).
//!
//! Disjoint lane ownership: `M1-G2` owns `crates/goat2-client-core/src/domains/media_studio/**` and
//! `crates/goat2-client-ffi/src/domains_parity_ffi.rs`.

use crate::domains::DomainError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Lifecycle state of a media generation job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaJobStatus {
    Queued,
    Running,
    Completed,
    Failed,
    Cancelled,
}

/// Typed error surface for `M1-G2` Media Studio domain operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MediaStudioDomainError {
    #[error("media job `{job_id}` was not found")]
    JobNotFound { job_id: String },
    #[error(transparent)]
    Domain(#[from] DomainError),
}
