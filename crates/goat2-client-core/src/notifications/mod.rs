//! Push notification policy, fatigue suppression, dismiss sync, and Live Activity payloads (`M1-H2`).
//!
//! Disjoint lane ownership: `M1-H2` owns `crates/goat2-client-core/src/notifications/**` and
//! `crates/goat2-client-ffi/src/notifications_ffi.rs`.

use crate::contracts::CoreContractError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Mobile push delivery platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PushPlatform {
    Apns,
    Fcm,
}

/// Action decision computed for an incoming push notification payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationActionKind {
    Display,
    SuppressFatigue,
    DismissExisting,
    UpdateLiveActivity,
    Ignore,
}

/// Typed error surface for `M1-H2` notification coordination operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NotificationError {
    #[error("invalid notification payload: {reason}")]
    InvalidPayload { reason: String },
    #[error("push registration failed: {reason}")]
    RegistrationFailed { reason: String },
    #[error(transparent)]
    Contract(#[from] CoreContractError),
}
