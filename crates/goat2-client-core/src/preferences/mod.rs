//! Typed client preferences store and deterministic JSON patch validator (`M1-G`).
//!
//! Pure deterministic core reusable by Web/WASM, iOS, and Android.
//!
//! Security & privacy defaults:
//! - [`AgentVisibilityScope::OwnedAgentsOnly`] by default so shared/workspace agent feeds stay
//!   scoped to owned agents unless explicitly opted in.
//! - [`NotificationPrivacyMode::SafeGeneric`] by default so lock-screen alerts never expose
//!   prompts, code, or secrets (`B-18`).

mod store;

#[cfg(test)]
mod tests;

pub use store::{
    MAX_LOCALE_BYTES, MAX_MACHINE_ID_BYTES, MAX_PREFERENCES_JSON_BYTES, PreferencesPatch,
    PreferencesStore,
};

use crate::contracts::CoreContractError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Theme mode selection persisted across iOS and Android native shells.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

/// Default visibility filter for agent lists and feeds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentVisibilityScope {
    /// Only show agents owned by the current user (default).
    #[default]
    OwnedAgentsOnly,
    /// Show all agents visible in the workspace.
    AllWorkspaceAgents,
}

/// Lock-screen notification content privacy mode (`B-18` privacy contract).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationPrivacyMode {
    /// Content-free generic copy on lock screen; never leaks prompts, code, or titles (default).
    #[default]
    SafeGeneric,
    /// Redacted preview text when explicitly opted in by the user.
    FullPreview,
}

/// Complete typed client preferences snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientPreferences {
    pub theme: ThemePreference,
    pub agent_visibility: AgentVisibilityScope,
    pub notification_privacy: NotificationPrivacyMode,
    pub compact_density: bool,
    pub haptics_enabled: bool,
    pub active_machine_id: Option<String>,
    pub live_activities_enabled: bool,
    pub sync_host_theme: bool,
    pub locale: String,
}

impl Default for ClientPreferences {
    fn default() -> Self {
        Self {
            theme: ThemePreference::System,
            agent_visibility: AgentVisibilityScope::OwnedAgentsOnly,
            notification_privacy: NotificationPrivacyMode::SafeGeneric,
            compact_density: false,
            haptics_enabled: true,
            active_machine_id: None,
            live_activities_enabled: true,
            sync_host_theme: true,
            locale: "system".into(),
        }
    }
}

/// Typed error surface for preferences operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PreferencesError {
    #[error("invalid preference `{key}`: {reason}")]
    InvalidPreference { key: String, reason: String },
    #[error(transparent)]
    Contract(#[from] CoreContractError),
}
