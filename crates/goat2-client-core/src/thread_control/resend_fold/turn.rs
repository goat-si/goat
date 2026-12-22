//! The running turn's controls, computed from the projector's fold and its turn signals.

use std::collections::HashSet;

use super::ThreadControlFoldProjector;
use crate::thread_control::resend_fold_types::ProjectedQueuedInput;
use crate::thread_control::turn_signals::FoldFacts;
use crate::thread_control::turn_state::{LocalTurnInput, TurnControlState};

impl ThreadControlFoldProjector {
    /// Stop, steering, follow-up mode, provider wait, compaction and starting label for this
    /// device. Ask again when an event arrives, and at RunStopState::recheck_at_ms.
    pub fn turn_control(&self, local: &LocalTurnInput) -> TurnControlState {
        self.turn_state(&self.split_queue().0, local)
    }

    pub(super) fn turn_state(
        &self,
        visible_queued_inputs: &[ProjectedQueuedInput],
        local: &LocalTurnInput,
    ) -> TurnControlState {
        let fold = FoldFacts {
            active_run_id: self.active_run_id.as_deref(),
            reached_engine: self.active_run_reached_engine,
            fenced: self.fenced,
            visible_queued_inputs,
        };
        self.turn.state(&fold, local)
    }

    /// The queue without the active run's inputs: messages a person sees waiting, and messages
    /// whose run is starting.
    pub(super) fn split_queue(&self) -> (Vec<ProjectedQueuedInput>, Vec<ProjectedQueuedInput>) {
        let ids = |list: &'_ [String]| list.iter().cloned().collect::<HashSet<String>>();
        let (active, starting) = (
            ids(&self.active_run_input_ids),
            ids(&self.starting_input_ids),
        );
        self.queued_inputs
            .iter()
            .filter(|input| !active.contains(&input.input_id))
            .cloned()
            .partition(|input| !starting.contains(&input.input_id))
    }
}
