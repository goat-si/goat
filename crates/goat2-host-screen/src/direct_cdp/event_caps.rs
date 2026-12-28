//! Bounds the text a page puts into console and exception events before they wait in the event queue.
//! Kept in step with apps/chrome-extension/src/consoleEventCaps.ts.

use serde_json::Value;

/// Bytes kept of one string.
const MAX_STRING_BYTES: usize = 64 * 1024;
/// What the values of one event may take together. After that a long string is left out whole and an array ends.
const MAX_EVENT_BUDGET: usize = 1024 * 1024;
/// What every value takes from the budget besides its text.
const VALUE_COST: usize = 64;
/// A string up to this long (a type, an id) always stays.
const SHORT_STRING_BYTES: usize = 64;
const LEFT_OUT: &str = "…[truncated]";

/// Cuts the strings in the params of a console or exception event. Other events stay as they are.
pub(super) fn cap_console_event(method: &str, params: &mut Value) {
    if matches!(
        method,
        "Runtime.consoleAPICalled" | "Runtime.exceptionThrown" | "Log.entryAdded"
    ) {
        cap(params, &mut { MAX_EVENT_BUDGET });
    }
}

fn cap(value: &mut Value, left: &mut usize) {
    *left = left.saturating_sub(VALUE_COST);
    match value {
        Value::String(text) if text.len() > SHORT_STRING_BYTES => {
            let end = text.floor_char_boundary(MAX_STRING_BYTES);
            // Never a shorter cut: what is left of a secret inside it could no longer be recognized and masked.
            if end > *left {
                *text = LEFT_OUT.to_owned();
                return;
            }
            *left -= end;
            if end < text.len() {
                // A copy, because truncate would keep the memory of the whole string.
                *text = text[..end].to_owned();
            }
        }
        Value::Array(items) => {
            let mut kept = 0;
            while kept < items.len() && *left > 0 {
                cap(&mut items[kept], left);
                kept += 1;
            }
            items.truncate(kept);
            items.shrink_to_fit();
        }
        Value::Object(fields) => fields.values_mut().for_each(|field| cap(field, left)),
        _ => {}
    }
}
