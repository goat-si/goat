//! The single-hop action witness (the retired Node helper's tabWitness.ts): one in-page read before an
//! input or navigation op and one after it, turned into `_verification` evidence. Hashes, counters
//! and booleans only; no evidence leaves the outcome honestly unverified.

use super::scripts::{self, PageActionWitness, PageWitnessArgs};
use super::tab::TabHandle;
use serde_json::Value;
use std::future::Future;
use std::time::Duration;

const INPUT_OPS: &[&str] = &[
    "click",
    "hover",
    "type_text",
    "paste",
    "press_key",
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
pub(crate) async fn with_action_witness<F>(handle: &TabHandle, op: &str, run: F) -> Value
where
    F: Future<Output = Value>,
{
    let input = INPUT_OPS.contains(&op);
    let nav = NAV_OPS.contains(&op);
    if !input && !nav {
        return run.await;
    }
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
