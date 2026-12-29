//! Shared wire-builder helpers for `usage_queue` closed-schema frame modules.

use serde_json::{Map, Value};

use crate::domains::usage_queue::UsageQueueError;
use crate::domains::usage_queue::wire_common::{WireMachineRef, validate_optional_machine};

/// Validates an optional machine reference and inserts `"machine"` into `obj` when present.
pub(crate) fn insert_opt_machine(
    obj: &mut Map<String, Value>,
    machine: Option<WireMachineRef>,
) -> Result<(), UsageQueueError> {
    if let Some(m) = validate_optional_machine(machine)? {
        let v = serde_json::to_value(m)
            .map_err(|err| UsageQueueError::invalid_json(err.to_string()))?;
        obj.insert("machine".to_owned(), v);
    }
    Ok(())
}
