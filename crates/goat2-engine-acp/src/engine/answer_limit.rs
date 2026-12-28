//! A used-up limit, or another failure, that the agent reports as its answer, in a prompt that ends
//! normally (#7517).

use goat2_engine_api::{AccountErrorCode, AccountSignal};

use super::*;
use crate::flavor::AcpFlavor;

/// The message for the person, and when the limit ends (RFC 3339).
pub(super) type Limit = (String, Option<String>);

/// The limit that the turn's latest message reports.
fn reported(flavor: &dyn AcpFlavor, turn: &ActiveTurn) -> Option<Limit> {
    flavor.answer_usage_limit(turn.projector.last_reply()?)
}

/// The failure other than a limit that the turn's latest message reports.
fn reported_failure(flavor: &dyn AcpFlavor, turn: &ActiveTurn) -> Option<String> {
    flavor.answer_failure(turn.projector.last_reply()?)
}

/// Whether the prompt ended on such a limit or failure. A newer prompt's output can already have arrived when
/// an older one settles, and then the latest message is not the older one's.
pub(super) fn ended_prompt(flavor: &dyn AcpFlavor, turn: &ActiveTurn, prompt_seq: u64) -> bool {
    let answered_at = turn.steps.answered_at_text_seq.get(&prompt_seq);
    let superseded = turn.prompt_seq != prompt_seq;
    if superseded && answered_at.is_some_and(|seq| *seq != turn.projector.assistant_text_seq()) {
        return false;
    }
    reported(flavor, turn).is_some() || reported_failure(flavor, turn).is_some()
}

/// How a prompt that ended normally ends its turn.
pub(super) fn done_outcome(
    flavor: &dyn AcpFlavor,
    turn: &ActiveTurn,
) -> (TurnOutcome, TurnItemStatus, Option<Limit>) {
    if let Some(limit) = reported(flavor, turn) {
        let reason = limit.0.clone();
        return (
            TurnOutcome::Failed { reason },
            TurnItemStatus::Failed,
            Some(limit),
        );
    }
    if let Some(reason) = reported_failure(flavor, turn) {
        return (TurnOutcome::Failed { reason }, TurnItemStatus::Failed, None);
    }
    let (outcome, status) = turn.resolve_done_outcome();
    (outcome, status, None)
}

/// What a limit that ended a prompt with result says about the account. A failed prompt reported
/// its account where its error was read (shared_prompt.rs).
pub(super) fn account_code(result: &Result<Value, String>) -> Option<AccountErrorCode> {
    let stop = result.as_ref().ok()?.get("stopReason");
    Some(match stop.and_then(Value::as_str) {
        Some("rate_limit") => AccountErrorCode::RateLimit,
        _ => AccountErrorCode::UsageLimit,
    })
}

/// Tells the host about the limit. code is None when the account was reported already.
pub(super) fn report(
    turn_id: &str,
    limit: Option<Limit>,
    code: Option<AccountErrorCode>,
    out: &mut Vec<EngineEvent>,
) {
    let Some((message, reset_at)) = limit else {
        return;
    };
    if let Some(code) = code {
        out.push(EngineEvent::AccountSignal {
            signal: AccountSignal::of(code).with_reset_at(reset_at.as_deref()),
        });
    }
    out.push(EngineEvent::UsageLimited {
        turn_id: Some(turn_id.to_owned()),
        message,
        reset_at,
    });
}
