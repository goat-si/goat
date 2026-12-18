//! Shell card projection cache and query contracts in the sibling shell store (`M1-C`).
//!
//! Disjoint lane ownership: `M1-C` owns `crates/goat2-client-cache/src/shell_cards.rs`.

use serde::{Deserialize, Serialize};

/// Persisted shell card row (`shell_cards`) backing cold-start Bots/Threads/Inbox rendering.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellCardRecord {
    pub environment_id: String,
    pub thread_id: String,
    pub kind: String,
    pub title: String,
    pub subtitle: String,
    pub sort_ts_ms: i64,
    pub json_blob: String,
}

/// Filter parameters for querying persisted `shell_cards`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellCardQuery {
    pub environment_id: Option<String>,
    pub kind: Option<String>,
    pub limit: Option<u32>,
}
