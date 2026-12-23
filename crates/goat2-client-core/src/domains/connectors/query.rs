//! What the screen asks for, and what only the app knows: whether the computer answers, and the sign-in it is running.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use super::ConnectAppsError;
use super::types::{ConnectAppCategory, ConnectAppsView};

/// A sign-in or install the app started. The host reports none of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectAppLocalState {
    Connecting,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectAppsQuery {
    pub view: ConnectAppsView,
    pub category: Option<ConnectAppCategory>,
    pub search: String,
    /// The computer cannot be reached and the snapshot is a saved one.
    pub offline: bool,
    /// The bot whose AI provider decides the Google consent. Without it the computer's policy applies.
    pub bot_id: Option<String>,
    /// By item key.
    pub local_states: BTreeMap<String, ConnectAppLocalState>,
    /// Item keys whose own OAuth client ID is known to be saved, besides those the host lists.
    pub client_configured_keys: BTreeSet<String>,
}

/// Empty text and `null` ask for the whole list.
pub(super) fn parse(raw: &str) -> Result<ConnectAppsQuery, ConnectAppsError> {
    if raw.trim().is_empty() {
        return Ok(ConnectAppsQuery::default());
    }
    serde_json::from_str::<Option<ConnectAppsQuery>>(raw)
        .map(Option::unwrap_or_default)
        .map_err(|error| ConnectAppsError::InvalidQuery(super::json_position("query", &error)))
}
