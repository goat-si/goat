//! Small helpers shared by the channel runtime, the channel manager, the bridge client and Slack OAuth.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

/// A trimmed, non-empty string field `k` of the JSON object `v`.
pub(crate) fn jstr(v: &Value, k: &str) -> Option<String> {
    Some(v.get(k)?.as_str()?.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// A random 12-character lowercase hex id (the first 12 characters of a simple UUID v4).
pub(crate) fn short_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..12].to_owned()
}

/// Wall-clock milliseconds since the Unix epoch (0 when the clock reads before the epoch).
pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
