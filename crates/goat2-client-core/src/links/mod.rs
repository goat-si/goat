//! Deep-link and universal-link parser with blocked external approval security rules (`M1-H1`).
//!
//! Disjoint lane ownership: `M1-H1` owns `crates/goat2-client-core/src/links/**` and
//! `crates/goat2-client-ffi/src/core_platform_ffi.rs`.

use crate::contracts::CoreContractError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Recognized GOAT 2 mobile URL schemes across production, preview, and dev builds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppLinkScheme {
    Goat2,
    Goat2Native,
    Goat2NativeDev,
    HttpsUniversal,
}

/// Security reason why an incoming external deep link must be rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockedLinkReason {
    ExternalApprovalForbidden,
    UnsupportedScheme,
    MalformedTarget,
}

/// Typed error surface for `M1-H1` deep-link routing operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DeepLinkError {
    #[error("deep link blocked ({reason:?}): {detail}")]
    Blocked {
        reason: BlockedLinkReason,
        detail: String,
    },
    #[error("malformed deep link URL: {reason}")]
    Malformed { reason: String },
    #[error(transparent)]
    Contract(#[from] CoreContractError),
}
