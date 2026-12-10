//! Input operations for the direct CDP tab.

use super::outcome::{dispatched_ok, lost_channel, refused};
use super::scripts::{self, PageWitnessArgs};
use super::tab::TabHandle;
use serde_json::{Map, Value, json};

fn valid_text(text: &str) -> bool {
    text.encode_utf16().count() <= 65_536
}

async fn witness(handle: &TabHandle, args: PageWitnessArgs) -> Option<scripts::PageActionWitness> {
    let args = serde_json::to_value(args).ok()?;
    let value = tokio::time::timeout(
        std::time::Duration::from_millis(300),
        handle.call_world(scripts::PAGE_WITNESS_FN, &[args]),
    )
    .await
    .ok()?
    .ok()?;
    scripts::parse_page_action_witness(&value)
}

pub(crate) async fn run(
    handle: &TabHandle,
    op: &str,
    request: &Map<String, Value>,
    _upload_roots: &[std::path::PathBuf],
) -> Value {
    if op != "type_text" {
        return refused("unsupported_op");
    }
    let Some(text) = request
        .get("text")
        .and_then(Value::as_str)
        .filter(|s| valid_text(s))
    else {
        return refused("params_not_allowed");
    };
    // Targeted typing is refused until target resolution is implemented.
    if request.contains_key("target") {
        return refused("unsupported_op");
    }
    let before = witness(
        handle,
        PageWitnessArgs {
            read_active_element: Some(true),
            ..Default::default()
        },
    )
    .await;
    if tokio::time::Instant::now() >= handle.deadline {
        return refused("expired");
    }
    if handle
        .cdp("Input.insertText", json!({"text": text}))
        .await
        .is_err()
    {
        return lost_channel();
    }
    let mut outcome = dispatched_ok(&handle.request_id, None);
    if let Some(before) = before {
        let after = witness(
            handle,
            PageWitnessArgs {
                since_mut_seq: Some(before.mut_seq),
                since_event_seq: Some(before.event_seq),
                settle_ms: Some(scripts::ACTION_SETTLE_MS),
                read_active_element: Some(true),
            },
        )
        .await;
        if let Some(after) = after {
            let mut evidence = scripts::witness_mutation_evidence(op, &before, &after);
            evidence.extend(scripts::witness_active_evidence(op, &before, &after));
            scripts::attach_evidence(&mut outcome, &evidence);
        }
    }
    outcome
}

#[cfg(test)]
#[path = "ops_input_tests.rs"]
mod tests;
