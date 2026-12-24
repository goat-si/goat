//! The marks a thread's move to another account of its provider leaves in the log (goat-si/goat#7245). Its running
//! turn ends as stopped by the host with [REASON], and the message [continue_input_id] names carries the work on.
//! Whoever waits for that turn waits for the one that message starts.

use crate::{Fold, InputId, RunFinished, RunId, RunOutcome, StoppedBy};

/// run.finished reason of a turn that a move ended.
pub const REASON: &str = "Moved to another account";

const CONTINUE_INPUT_PREFIX: &str = "account-move:";

/// Whether a run ended because its thread was moved, so its work goes on.
pub fn ended(finished: &RunFinished) -> bool {
    finished.outcome == RunOutcome::Interrupted
        && finished.stopped_by == Some(StoppedBy::Host)
        && finished.reason.as_deref() == Some(REASON)
}

/// The message that carries on the work of run. One run is continued once.
pub fn continue_input_id(run: &RunId) -> InputId {
    InputId::new(format!("{CONTINUE_INPUT_PREFIX}{run}"))
}

/// Whether the message carries on a turn that a move ended.
pub fn is_continue_input(input_id: &InputId) -> bool {
    input_id.as_str().starts_with(CONTINUE_INPUT_PREFIX)
}

/// Whether the work of a turn that a move ended still waits in the queue.
pub fn waits_to_continue(fold: &Fold) -> bool {
    fold.queued_inputs
        .iter()
        .any(|queued| is_continue_input(&queued.input_id))
}
