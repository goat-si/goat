//! Where an app observation comes from.

use serde_json::Value;

/// The basis of an observation the helper answered from accessibility notifications.
pub const BASIS_NOTIFICATIONS: &str = "notifications";

/// True for an observation that did not read the window. It must not count as having looked at it.
pub fn answered_from_notifications(value: &Value) -> bool {
    value.get("basis").and_then(Value::as_str) == Some(BASIS_NOTIFICATIONS)
}
