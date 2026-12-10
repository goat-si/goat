//! Wait ops (being built; answers unsupported_op until it lands).

use super::outcome::refused;
use super::tab::TabHandle;
use serde_json::{Map, Value};

pub(crate) async fn run(handle: &TabHandle, op: &str, request: &Map<String, Value>) -> Value {
    let _ = (handle, op, request);
    refused("unsupported_op")
}
