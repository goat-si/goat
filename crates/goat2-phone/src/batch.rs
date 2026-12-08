//! Ordered, fail-closed batch stepping shared by [`crate::CommandEngine::execute_batch`] and the
//! adapter's batch path for steps that must run through the adapter (waits on sidecar devices).

use std::future::Future;

use crate::protocol::{BatchActionReceipt, CommandReceipt, CommandVerdict, PhoneCommand};

/// Runs `steps` in order through `run`. Every executed step's receipt is kept. A confirmed step
/// counts as completed; a refused step makes the batch refused and stops it only when
/// `stop_on_failure` is set; an unverifiable step makes the batch unverifiable and always stops it,
/// because its effect on the device is unknown.
pub(crate) async fn run_batch_steps<F, Fut>(
    steps: Vec<PhoneCommand>,
    stop_on_failure: bool,
    mut run: F,
) -> BatchActionReceipt
where
    F: FnMut(PhoneCommand) -> Fut,
    Fut: Future<Output = CommandReceipt>,
{
    let total_steps = steps.len();
    let mut receipts = Vec::with_capacity(total_steps);
    let mut completed_steps = 0usize;
    let mut halted = false;
    let mut final_verdict = CommandVerdict::Confirmed;

    for step in steps {
        let receipt = run(step).await;
        let verdict = receipt.verdict;
        receipts.push(receipt);
        match verdict {
            CommandVerdict::Confirmed => completed_steps += 1,
            CommandVerdict::Refused => {
                final_verdict = CommandVerdict::Refused;
                if stop_on_failure {
                    halted = true;
                    break;
                }
            }
            CommandVerdict::Unverifiable => {
                final_verdict = CommandVerdict::Unverifiable;
                halted = true;
                break;
            }
        }
    }

    BatchActionReceipt {
        completed_steps,
        total_steps,
        halted,
        final_verdict,
        receipts,
    }
}
