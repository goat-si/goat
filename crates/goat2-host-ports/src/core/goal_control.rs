//! Pure goal control helpers, including engine-agnostic auto-pause on `USER_STOP`.

use goat2_contracts::{ProviderGoal, ProviderGoalStatus};

/// Returns a paused copy of `goal` when a user stop (`USER_STOP`) interrupts a thread whose
/// native goal is currently `Active`, or `None` if no goal is active.
pub fn goal_paused_on_user_stop(goal: Option<&ProviderGoal>) -> Option<ProviderGoal> {
    let active = goal.filter(|g| g.status == ProviderGoalStatus::Active)?;
    let mut paused = active.clone();
    paused.status = ProviderGoalStatus::Paused;
    Some(paused)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_goal(status: ProviderGoalStatus) -> ProviderGoal {
        ProviderGoal {
            objective: "Keep tests green".into(),
            status,
            tokens_used: Some(100),
            token_budget: None,
            time_used_seconds: Some(12),
            checks: Some(1),
            last_check: None,
        }
    }

    #[test]
    fn user_stop_auto_pauses_only_active_goals() {
        let active = sample_goal(ProviderGoalStatus::Active);
        let paused = goal_paused_on_user_stop(Some(&active)).expect("active goal pauses");
        assert_eq!(paused.status, ProviderGoalStatus::Paused);
        assert_eq!(paused.objective, active.objective);

        assert!(goal_paused_on_user_stop(Some(&sample_goal(ProviderGoalStatus::Paused))).is_none());
        assert!(
            goal_paused_on_user_stop(Some(&sample_goal(ProviderGoalStatus::Complete))).is_none()
        );
        assert!(goal_paused_on_user_stop(None).is_none());
    }
}
