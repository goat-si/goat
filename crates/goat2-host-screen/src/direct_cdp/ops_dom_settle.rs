//! dom_settle: waits inside the page until its DOM stops changing.
//!
//! The script (js/dom_settle.js) runs in the isolated world, changes nothing in the page and answers counts
//! only. A page that keeps changing (`noisy`) or runs out of time (`timeout`) is an answer. An open JavaScript dialog
//! is a refusal, because the page cannot run or take input until somebody answers it.

use super::super::ops::race_with_dialog;
use super::super::outcome::{ok_value, refused};
use super::super::scripts;
use super::super::tab::{OpError, TabHandle};
use goat2_contracts::screen_relay::{
    SCREEN_TAB_DOM_CEILING_DEFAULT_MS, SCREEN_TAB_DOM_QUIET_DEFAULT_MS,
    SCREEN_TAB_DOM_SETTLE_DEFAULT_MS,
};
use serde_json::{Map, Value, json};
use std::time::Duration;
use tokio::time::Instant;

/// Kept free before the step deadline, so the answer still arrives in time.
const REPLY_RESERVE: Duration = Duration::from_millis(50);
/// Tries in a row the page may leave unanswered while one document replaces another.
const MAX_FAILED_RUNS: u32 = 20;
const FAILED_RUN_PAUSE: Duration = Duration::from_millis(25);

fn answer(status: &str, mutations: u64, started: Instant) -> Value {
    ok_value(
        json!({
            "status": status,
            "settled": status == "settled",
            "elapsedMs": started.elapsed().as_millis() as u64,
            "mutations": mutations,
        }),
        false,
    )
}

pub(super) async fn run(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let millis = |key: &str, default: u32| match request.get(key) {
        None => Some(u64::from(default)),
        Some(value) => value.as_u64(),
    };
    let (Some(quiet), Some(ceiling), Some(timeout)) = (
        millis("quietMs", SCREEN_TAB_DOM_QUIET_DEFAULT_MS),
        millis("noisyCeilingMs", SCREEN_TAB_DOM_CEILING_DEFAULT_MS),
        millis("timeoutMs", SCREEN_TAB_DOM_SETTLE_DEFAULT_MS),
    ) else {
        return refused("params_not_allowed");
    };
    let started = Instant::now();
    let last_answer = handle
        .deadline
        .checked_sub(REPLY_RESERVE)
        .unwrap_or(started);
    if started >= last_answer {
        return refused("expired");
    }
    let until = (started + Duration::from_millis(timeout)).min(last_answer);
    let mut failed_runs = 0;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return answer("timeout", 0, started);
        }
        let args = json!({
            "quietMs": quiet,
            "noisyCeilingMs": ceiling,
            "timeoutMs": left.as_millis() as u64,
        });
        let watched = race_with_dialog(
            handle,
            handle.call_world(scripts::DOM_SETTLE_FN, std::slice::from_ref(&args)),
        );
        // The page's own timers can be late, so this side ends the wait too.
        let grace = until + REPLY_RESERVE / 2;
        let Ok(watched) = tokio::time::timeout_at(grace, watched).await else {
            return answer("timeout", 0, started);
        };
        match watched {
            Ok(None) => return refused("unavailable"),
            Ok(Some(reply)) => {
                let status = reply["status"]
                    .as_str()
                    .filter(|status| matches!(*status, "settled" | "noisy" | "timeout"));
                return match (status, reply["mutations"].as_u64()) {
                    (Some(status), Some(mutations)) => answer(status, mutations, started),
                    _ => refused("unavailable"),
                };
            }
            Err(OpError::Expired) => return refused("expired"),
            Err(OpError::Closed) => return refused("tab_closed"),
            // Another document took the page's place: watch that one for the time left.
            Err(OpError::Failed) => {
                failed_runs += 1;
                if failed_runs >= MAX_FAILED_RUNS {
                    return refused("unavailable");
                }
                tokio::time::sleep(FAILED_RUN_PAUSE).await;
            }
        }
    }
}

#[cfg(test)]
#[path = "ops_dom_settle_tests.rs"]
mod tests;
