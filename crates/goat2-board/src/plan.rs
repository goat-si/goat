//! Board plan updates with optimistic concurrency on the revision.

use crate::{BoardError, BoardResult, validate::validate_plan};
use goat2_contracts::{BoardId, BoardPlan, BoardPlanUpdateInput};
pub fn empty_plan(board_id: &BoardId) -> BoardPlan {
    BoardPlan {
        board_id: board_id.clone(),
        revision: 0,
        goal: None,
        outcomes: vec![],
        updated_at: None,
    }
}
pub fn apply_update(
    current: &BoardPlan,
    input: &BoardPlanUpdateInput,
    updated_at: String,
) -> BoardResult<BoardPlan> {
    validate_plan(input)?;
    if input.expected_revision != current.revision {
        return Err(BoardError::PlanConflict {
            current_revision: current.revision,
        });
    }
    let revision = current
        .revision
        .checked_add(1)
        .ok_or_else(|| BoardError::InvalidInput("plan revision exhausted".into()))?;
    Ok(BoardPlan {
        board_id: current.board_id.clone(),
        revision,
        goal: input.goal.clone(),
        outcomes: input.outcomes.clone(),
        updated_at: Some(updated_at),
    })
}
