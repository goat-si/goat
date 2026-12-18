//! Namespaced key-value entries in the sibling shell store (`M1-C`).
//!
//! Disjoint lane ownership: `M1-C` owns `crates/goat2-client-cache/src/kv.rs`.

use serde::{Deserialize, Serialize};

/// One namespaced KV entry persisted in `kv_entries (namespace, key, value, updated_at)`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KvEntry {
    pub namespace: String,
    pub key: String,
    pub value: String,
    pub updated_at_ms: i64,
}
