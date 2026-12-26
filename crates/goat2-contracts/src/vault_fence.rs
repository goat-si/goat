//! What a host says about its Vault fence, which hides GOAT's data folder from agents.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Sent only by a host on which the fence can be turned on.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VaultFenceHostStatus {
    /// Running sessions whose fence holds in full now. Always 0 while the setting is off.
    pub enforced: u32,
    /// Other sessions that run while the setting is on, at most 32.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<VaultFenceGap>>")]
    #[schemars(length(max = 32))]
    pub not_enforced: Vec<VaultFenceGap>,
}

/// A session whose fence does not hold in full.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VaultFenceGap {
    pub thread_id: crate::ThreadId,
    pub title: String,
    /// Why, for a person.
    pub message: String,
}
