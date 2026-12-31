//! The single-hop action witness (the retired Node helper's tabWitness.ts): one in-page read before an
//! input or navigation op and one after it, turned into `_verification` evidence. Hashes, counters
//! and booleans only; no evidence leaves the outcome honestly unverified.

use super::scripts::{self, PageActionWitness, PageWitnessArgs};
use super::tab::TabHandle;
use serde_json::Value;
use std::future::Future;
use std::time::Duration;

const INPUT_OPS: &[&str] = &[
    "hover",
    "type_text",
    "paste",
    "set_value",
    "select",
    "select_text",
    "drag",
    "upload",
];
const NAV_OPS: &[&str] = &["navigate", "history", "reload"];
const WITNESS_READ_MS: u64 = 250;

async fn read(handle: &TabHandle, args: PageWitnessArgs) -> Option<PageActionWitness> {
    // An open dialog blocks page scripts: the read would wait until it closes.
    if handle.with_tab(|t| t.dialog.is_some()) != Some(false) {
        return None;
    }
    let budget = Duration::from_millis(WITNESS_READ_MS + args.settle_ms.unwrap_or(0));
    let args = serde_json::to_value(args).ok()?;
    let value = tokio::time::timeout(budget, handle.call_world(scripts::PAGE_WITNESS_FN, &[args]))
        .await
        .ok()?
        .ok()?;
    scripts::parse_page_action_witness(&value)
}

/// Runs `op` between two witness reads and attaches what they prove (other ops run unchanged).
pub(crate) fn with_action_witness<'a>(
    handle: &'a TabHandle,
    op: &'a str,
    run: impl Future<Output = Value> + 'a,
) -> impl Future<Output = Value> + 'a {
    // The dispatch future spans all operations. Keep it off the stack of the two witness reads.
    let run = Box::pin(run);
    async move {
        // A click starts its own witness once the target is uncovered, a key once its field has the focus.
        if !INPUT_OPS.contains(&op) && !NAV_OPS.contains(&op) {
            return run.await;
        }
        measure(handle, op, run).await
    }
}

pub(super) async fn measure(
    handle: &TabHandle,
    op: &str,
    run: impl Future<Output = Value>,
) -> Value {
    let nav = NAV_OPS.contains(&op);
    let input = !nav;
    let had_dialog = handle.with_tab(|t| t.dialog.is_some()).unwrap_or(false);
    let before_url = handle.with_tab(|t| t.url.clone()).unwrap_or_default();
    let before = if had_dialog {
        None
    } else {
        read(
            handle,
            PageWitnessArgs {
                read_active_element: Some(input),
                ..Default::default()
            },
        )
        .await
    };
    let mut outcome = run.await;
    if outcome.get("kind").and_then(Value::as_str) != Some("ok") {
        return outcome;
    }
    let mut evidence = Vec::new();
    let (dialog_now, url_now) = handle
        .with_tab(|t| (t.dialog.is_some(), Some(t.url.clone())))
        .unwrap_or((false, None));
    if !had_dialog && dialog_now {
        evidence.push("observed:dialog_opened".to_owned());
    }
    if op != "type_text" && url_now.is_some_and(|u| u != before_url) {
        evidence.push("observed:url_changed".to_owned());
    }
    if let Some(before) = before
        && !dialog_now
    {
        let after = read(
            handle,
            PageWitnessArgs {
                since_mut_seq: Some(before.mut_seq),
                since_event_seq: Some(before.event_seq),
                settle_ms: Some(if nav { 0 } else { scripts::ACTION_SETTLE_MS }),
                read_active_element: Some(input),
            },
        )
        .await;
        if let Some(after) = after {
            evidence.extend(scripts::witness_mutation_evidence(op, &before, &after));
            if input {
                evidence.extend(scripts::witness_active_evidence(op, &before, &after));
            }
        }
    }
    scripts::attach_evidence(&mut outcome, &evidence);
    outcome
}
