//! Browser Live View and Phone/Device CUA preview stream & control queue (`M1-G2`).
//!
//! Disjoint lane ownership: `M1-G2` owns `crates/goat2-client-core/src/domains/live_view/**` and
//! `crates/goat2-client-ffi/src/domains_parity_ffi.rs`.

use crate::domains::DomainError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Target surface rendered by a live preview stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveViewTargetKind {
    BrowserTab,
    DesktopApp,
    PhoneDevice,
}

/// Typed error surface for `M1-G2` Live View domain operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LiveViewDomainError {
    #[error("live view session `{session_id}` is not active")]
    SessionInactive { session_id: String },
    #[error(transparent)]
    Domain(#[from] DomainError),
}
