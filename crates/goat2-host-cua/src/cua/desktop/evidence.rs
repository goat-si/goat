//! Port of v1 apps/server/src/screenCode/DesktopEvidence.ts @ 916b5ccc1b2.

use super::driver_replies::{DispatchCategory, DispatchResult};
use super::driver_replies::{driver_error, driver_value};
use super::observe::{CELL_RESERVE_MS, MIN_CALL_MS};
use super::window_intent::hit_close_button;
use super::windows::{CellWindowTracker, CellWindowsOutcome, WindowEntry, parse_window_list};
use crate::cua::action_outcome::{
    ActionOutcomeInput, EffectKind, OutcomeStatus, classify_action_outcome,
};
use crate::cua::screen_error::ScreenRunError;
use async_trait::async_trait;
use serde_json::{Value, json};
use std::collections::HashMap;

/// DesktopEvidence.ts:59: a grouped click cannot prove that a window closed.
pub fn without_unproven_close(tool: &str, mut result: DispatchResult) -> DispatchResult {
    if result.category == DispatchCategory::Confirmed
        && hit_close_button(tool, result.value.as_ref())
    {
        result.category = DispatchCategory::Unverifiable;
        result.safety = classify_action_outcome(
            ActionOutcomeInput::new(EffectKind::Write, OutcomeStatus::Indeterminate)
                .dispatched(true),
        );
        result.recovery_action =
            Some(crate::cua::refusal_routing::RecoveryAction::UseDifferentTool);
    }
    result
}

/// Driver reads used to establish and finish the cell's window baseline.
#[async_trait]
pub trait EvidenceDriver: Send + Sync {
    async fn list_windows(&self, pid: u64, deadline_ms: i64) -> Result<Value, Box<ScreenRunError>>;
    fn now_ms(&self) -> i64;
}

/// DesktopEvidence.ts:518: finish each process within the remaining cell budget.
pub async fn finish_cell_tracker(
    driver: &dyn EvidenceDriver,
    tracker: Option<&CellWindowTracker>,
    skip_end_read: bool,
    cell_deadline_ms: Option<i64>,
) -> Result<CellWindowsOutcome, Box<ScreenRunError>> {
    let Some(tracker) = tracker else {
        return Ok(CellWindowsOutcome::default());
    };
    if skip_end_read {
        return Ok(tracker.finish(None));
    }
    let mut ends = HashMap::new();
    for pid in tracker.pids() {
        let now = driver.now_ms();
        let cap = cell_deadline_ms.unwrap_or(now + CELL_RESERVE_MS + 1500);
        let remain = 1500.min(cap - now - CELL_RESERVE_MS);
        // The shared frame host's list says nothing about the windows one app opened.
        if remain < MIN_CALL_MS || crate::cua::windows_hosted::is_frame_host(pid) {
            ends.insert(pid, None);
            continue;
        }
        let reply = tokio::time::timeout(
            std::time::Duration::from_millis(remain as u64),
            driver.list_windows(pid, now + CELL_RESERVE_MS + remain),
        )
        .await;
        let value = match reply {
            Ok(Err(e)) if matches!(e.code, "stopped_by_person" | "screen_locked") => return Err(e),
            Ok(Ok(reply)) => {
                let error = driver_error(&reply, Some("list_windows"), Some(&json!({"pid":pid})));
                if let Some(error) = error {
                    if matches!(error.code, "stopped_by_person" | "screen_locked") {
                        return Err(Box::new(error));
                    }
                    None
                } else {
                    parse_window_list(driver_value(&reply), pid, None)
                }
            }
            _ => None,
        };
        ends.insert(pid, value);
    }
    Ok(tracker.finish(Some(&ends)))
}

/// DesktopEvidence.ts:568: reuse the bind listing for a batch when it belongs to this cell.
#[allow(clippy::too_many_arguments)] // v1 seedBatchBaseline's own arguments
pub async fn seed_batch_baseline(
    driver: &dyn EvidenceDriver,
    tracker: &mut CellWindowTracker,
    pid: u64,
    has_calls: bool,
    bound_in_cell: bool,
    bound_windows: Option<&[WindowEntry]>,
    deadline_ms: i64,
    batch_cap_ms: i64,
) -> Result<(), Box<ScreenRunError>> {
    if !has_calls || tracker.has_pid(pid) {
        return Ok(());
    }
    if bound_in_cell && let Some(windows) = bound_windows {
        tracker.record_before(pid, Some(windows));
        return Ok(());
    }
    let now = driver.now_ms();
    let remain = (deadline_ms - batch_cap_ms - CELL_RESERVE_MS - now).min(1500);
    let value = if remain < MIN_CALL_MS {
        None
    } else {
        match tokio::time::timeout(
            std::time::Duration::from_millis(remain as u64),
            driver.list_windows(pid, now + CELL_RESERVE_MS + remain),
        )
        .await
        {
            Ok(Err(e))
                if matches!(
                    e.code,
                    "user_interacting" | "screen_locked" | "stopped_by_person"
                ) =>
            {
                return Err(e);
            }
            Ok(Ok(reply)) => {
                let error = driver_error(&reply, Some("list_windows"), Some(&json!({"pid":pid})));
                if let Some(error) = error {
                    if matches!(
                        error.code,
                        "user_interacting" | "screen_locked" | "stopped_by_person"
                    ) {
                        return Err(Box::new(error));
                    }
                    None
                } else {
                    parse_window_list(driver_value(&reply), pid, None)
                }
            }
            _ => None,
        }
    };
    tracker.record_before(pid, value.as_deref());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // DesktopEvidence.ts:59-66: a close hit alone cannot prove the window closed.
    #[test]
    fn without_unproven_close_keeps_dispatched_write_indeterminate() {
        let result = DispatchResult {
            value: Some(json!({"hit": {"role": "AXButton", "name": "close button"}})),
            category: DispatchCategory::Confirmed,
            warnings: vec![],
            evidence: vec![],
            safety: classify_action_outcome(ActionOutcomeInput::new(
                EffectKind::Write,
                OutcomeStatus::Completed,
            )),
            recovery_action: None,
        };
        let result = without_unproven_close("click", result);
        assert_eq!(result.category, DispatchCategory::Unverifiable);
        assert_eq!(result.safety.code, "write_indeterminate");
        assert!(result.safety.possible_commit);
    }
}
