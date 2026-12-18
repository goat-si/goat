//! Client preferences, appearance tokens, and saved-view configuration (`M1-H1`).
//!
//! Disjoint lane ownership: `M1-H1` owns `crates/goat2-client-core/src/preferences/**` and
//! `crates/goat2-client-ffi/src/core_platform_ffi.rs`.

use crate::contracts::CoreContractError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Theme mode selection persisted across iOS and Android native shells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreference {
    System,
    Light,
    Dark,
}

/// Typed error surface for `M1-H1` preferences operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PreferencesError {
    #[error("invalid preference `{key}`: {reason}")]
    InvalidPreference { key: String, reason: String },
    #[error(transparent)]
    Contract(#[from] CoreContractError),
}
