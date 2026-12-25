//! Task-local cell input deadline budget checked right before device-mutating adapter writes.
//!
//! A screen cell enforces a minimum remaining wall-clock margin before sending device input
//! (#6352). Because policy checks and accessibility/foreground probes can consume seconds between
//! initial admission and the wire write (#6408 P1), the engine scopes the active [`InputBudget`]
//! around adapter calls so the adapter re-checks the remaining margin immediately before writing
//! to the device and refuses cleanly with `deadline_exceeded` (`nothing_sent: true`) instead of
//! sending an input that will time out mid-flight and taint the session.

use std::future::Future;
use std::time::Duration;

use serde_json::json;

use crate::protocol::{ActionEffect, CommandReceipt, CommandVerdict};

/// Remaining cell deadline requirement for a device-mutating input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputBudget {
    pub deadline: tokio::time::Instant,
    pub min_remaining: Duration,
}

tokio::task_local! {
    static ACTIVE_INPUT_BUDGET: InputBudget;
}

/// Runs `fut` with `budget` active for pre-write deadline checks inside [`crate::Goat2PhoneAdapter`].
pub async fn scope_input_budget<F: Future>(budget: InputBudget, fut: F) -> F::Output {
    ACTIVE_INPUT_BUDGET.scope(budget, fut).await
}

/// Returns `true` when no budget is scoped or at least `min_remaining` stays before `deadline`.
pub(crate) fn has_input_budget() -> bool {
    ACTIVE_INPUT_BUDGET
        .try_with(|budget| {
            budget
                .deadline
                .saturating_duration_since(tokio::time::Instant::now())
                >= budget.min_remaining
        })
        .unwrap_or(true)
}

/// Time left before the cell's deadline, or `None` when no budget is scoped.
pub(crate) fn time_left() -> Option<Duration> {
    ACTIVE_INPUT_BUDGET
        .try_with(|budget| {
            budget
                .deadline
                .saturating_duration_since(tokio::time::Instant::now())
        })
        .ok()
}

/// Fail-closed unsent refusal returned when remaining cell time dropped below the input margin
/// before a device write was sent.
pub(crate) fn deadline_exceeded_receipt(method: &str) -> CommandReceipt {
    CommandReceipt {
        verdict: CommandVerdict::Refused,
        effect: ActionEffect::NotSent,
        snapshot_id: None,
        error_code: Some("deadline_exceeded".to_owned()),
        nothing_sent: true,
        detail: json!({
            "method": method,
            "reason": "too little cell time left before device write; nothing was sent",
        }),
    }
}
